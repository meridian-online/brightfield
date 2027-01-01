//! The chart's shelf in the window: the band under the hero's header and what it reads from the
//! page, its keys, its list and the card it hangs as, what the list decides, and the Outline's
//! chips.

use std::collections::BTreeSet;

use brightfield_engine::nearest::bin_source_column;
use brightfield_spec::ast::{BinOperand, SpecValue, ValueOrParamRef};
use brightfield_spec::transform::ChannelExpr;
use brightfield_workbench::channel::{ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::PaneKey;
use meridian_egui::{ModalChrome, ModalLayer};

use crate::app::{ChartDoc, CHART};
use crate::design::Mode;
use crate::pipeline::Composed;
use crate::protocol::OUTLINE;
use crate::shelf::{
    draw_layer_strip, BandDrawn, Binding, CardDrawn, ChannelSettings, LayerStripDrawn, ListColumn,
    ListReport, ListTab, RowEdit, ShelfBand, ShelfChannels, ShelfLayer, LAYER_STRIP_HEIGHT,
};
use crate::shelf_edit::shelf_layers;

use super::{
    chrome, is_bare_tab, node_move, shelf_entry_key, AssetId, ChartView, MeridianApp, Severity,
    Toast,
};

/// One table offered in the shelf's Add layer sheet.
#[derive(Debug, Clone)]
pub(super) struct AddLayerChoice {
    pub(super) id: AssetId,
    pub(super) label: String,
    pub(super) detail: String,
}

/// The sheet opened by `+ Add layer` on the shelf: pick a table from the
/// Protocol to layer marks onto the chart.
#[derive(Debug)]
pub(super) struct AddLayerSheet {
    pub(super) choices: Vec<AddLayerChoice>,
    pub(super) selected: usize,
    pub(super) rows: Vec<egui::Rect>,
}

/// Whether the shelf takes `event` out of the frame's input when it holds the
/// keys: a bare key press, and the text a keystroke makes. With the query or a
/// typed row's field typing, a shifted key is text too, so a `?` typed in it is
/// not a help sheet, and so is a key held with ⌥, which types characters on
/// macOS: ⌥C typed there opens no ribbon tab. A key with the command or control
/// held is the window's and is left.
fn shelf_owns(event: &egui::Event, typing: bool) -> bool {
    match event {
        egui::Event::Key {
            pressed: true,
            modifiers,
            ..
        } => modifiers.is_none() || (typing && !modifiers.command && !modifiers.ctrl),
        egui::Event::Text(_) => true,
        _ => false,
    }
}

/// **The hero pane's shelf, as the window holds it.**
///
/// The band's own state — which cell is open, which column is a preview — is
/// [`ShelfBand`]'s. What this adds is what only the window knows: whether the
/// band has the keys, the title the cell's list is headed with, and what the
/// band drew on the last frame, so a click on a cell and a key that opens one
/// reach the same list.
///
/// **Three levels, and `Esc` takes one a press.** The pane holds the keys until
/// `e` hands them to the band; a cell opened from the band opens its
/// list, which then holds them; `Esc` leaves the list for the band, and the band
/// for the pane. `back-out-of-shelf` is the registry's verb for each step.
#[derive(Default)]
pub(super) struct ShelfHold {
    /// The band over the hero's channels, built on the first frame that has a
    /// hero to read them from.
    pub(super) band: Option<ShelfBand>,
    /// Whether the band has the keys: the first level, and the second while no
    /// list is open.
    pub(super) holds: bool,
    /// The title a cell's list is headed with: the hero pane's own.
    tile: String,
    /// What the band drew on the last frame. `None` on a frame that drew no band:
    /// cleared with the frame's other records and written by
    /// [`carve_shelf_band`].
    pub(super) drawn: Option<BandDrawn>,
    /// Index of the editable layer in [`shelf_layers`] currently targeted by
    /// the shelf band. Reset to `0` on document swap and clamped when layers
    /// are removed.
    pub(super) active_layer: usize,
    /// Whether `+ Add layer` is available on the shelf this frame, derived from
    /// [`MeridianApp::can_add_layer`] at the head of each frame.
    pub(super) can_add_layer: bool,
    /// The held table's name, which the layer strip shows for a layer whose mark
    /// reads that table under a name of the page's own ([`names_held_table`]).
    /// Set at the head of each frame.
    pub(super) held_label: Option<String>,
    /// What the shelf's layer strip drew on the last frame, when drawn.
    pub(super) layer_strip: Option<LayerStripDrawn>,
    /// Whether the window draws the band at all. A capture clears it: the band
    /// is authoring chrome, and a picture of the dashboard derives from the spec
    /// alone.
    pub(super) enabled: bool,
    /// The card the list was drawn as on the last frame. `None` on a frame that
    /// had no list open: cleared with the frame's other records and written by
    /// [`MeridianApp::shelf_card`].
    card: Option<CardDrawn>,
    /// The channel, tab and typing state of the open cell's list as the
    /// frame's canvas begins: [`carve_shelf_band`] reads it, since the list is
    /// the model's and the carving is not handed the model.
    pub(super) list_state: Option<crate::app::ShelfListState>,
    /// Whether the shelf list was opened on this frame from outside the card
    /// (for instance, by clicking a chart's axis title), so a floating
    /// card drawn at the end of the same frame does not mistake that click for
    /// an outside-click dismiss. Cleared at the head of every frame.
    pub(super) opened_this_frame: bool,
}

impl ShelfHold {
    /// A shelf that draws, with no cell open and the keys with the pane.
    pub(super) fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }
}

/// **The shelf band, carved out of the head of the hero pane's body**, and the
/// body that is left.
///
/// The band is [`BAND_HEIGHT`] high and the pane's width, directly under the
/// pane's header, and the hero's plot gives up that height: the rect handed back
/// is `body` with its top moved down by it, and the page is composed in that.
/// The header is derived from the body `pane_body_drawn` returned, not from this one,
/// so the band does not read as a taller header.
///
/// **The channels come from the hero's own plot**, the first the composition
/// placed, read out of the live spec. A document with no live dashboard behind it
/// (a shipped start, a capture's) has no spec to read and gets no band, as does a
/// window whose shelf is switched off: both hand `body` back whole.
pub(super) fn carve_shelf_band(
    ui: &mut egui::Ui,
    mut body: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    title: &str,
    mode: Mode,
) -> egui::Rect {
    charts.shelf.drawn = None;
    charts.shelf.layer_strip = None;
    if !charts.shelf.enabled {
        return body;
    }
    let layers = hero_shelf_layers(&charts.doc);
    if layers.is_empty() {
        return body;
    }
    let active_layer = charts.shelf.active_layer.min(layers.len() - 1);
    charts.shelf.active_layer = active_layer;
    let Some(mut channels) = hero_shelf_channels_for_layer(&charts.doc, active_layer) else {
        return body;
    };
    // A mark under the list's cursor is drawn and not kept, so the cells stay
    // those of the mark kept, which the list's keys and a click go to.
    if matches!(charts.doc.shelf_preview(), Some((ShelfChannel::Mark, _))) {
        channels.own = charts
            .doc
            .shelf_kept_page()
            .and_then(|(live, composed)| {
                page_shelf_channels_for_layer(live, composed, active_layer)
            })
            .and_then(|kept| kept.own);
    }
    if layers.len() > 1 || charts.shelf.can_add_layer {
        let strip_h = LAYER_STRIP_HEIGHT.min(body.height());
        let strip_rect = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), strip_h));
        let mut strip_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(strip_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let named: Vec<ShelfLayer> = layers
            .iter()
            .cloned()
            .map(|mut layer| {
                if let (Some(table), Some(held)) = (&layer.table, &charts.shelf.held_label) {
                    if names_held_table(table, held) {
                        layer.table = Some(held.clone());
                    }
                }
                layer
            })
            .collect();
        let strip = draw_layer_strip(
            &mut strip_ui,
            &named,
            active_layer,
            charts.shelf.can_add_layer,
            mode,
        );
        if strip.clicked_layer.is_some() || strip.remove_layer.is_some() || strip.add_layer_clicked
        {
            ui.ctx().request_repaint();
        }
        charts.shelf.layer_strip = Some(strip);
        body = egui::Rect::from_min_max(egui::pos2(body.left(), body.top() + strip_h), body.max);
    }
    let height = BAND_HEIGHT.min(body.height());
    let band_rect = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), height));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let band = charts
        .shelf
        .band
        .get_or_insert_with(|| ShelfBand::new(channels.clone()));
    band.set_channels(channels.clone());
    // A cell marks what is set on its channel: the dot, and a scale that is not
    // linear. A hero with no spec to read from has nothing set to mark.
    let active_table = layers
        .get(active_layer)
        .and_then(|l| l.table.as_deref())
        .map(str::to_owned);
    let is_held_layer = active_table.as_deref().is_none_or(|name| {
        charts
            .shelf
            .held_label
            .as_deref()
            .is_some_and(|held| names_held_table(name, held) || name.eq_ignore_ascii_case(held))
    });
    // Populate a secondary layer's profiles on demand when it is selected or
    // restored so the band uses the secondary source immediately (before the
    // picker opens) and never substitutes held-table profiles when unresolved.
    // Expand profiled `STRUCT` columns into their leaf fields on both held and
    // secondary layers so shelf chips, coordinate-pair detection, and colour
    // auto-pivot moments match `active_layer_profiles`.
    let expanded_layer: Vec<brightfield_engine::ColumnProfile> = if is_held_layer {
        brightfield_engine::ColumnProfile::expand_struct_fields(table)
    } else if let Some(name) = active_table.as_deref() {
        charts
            .doc
            .layer_table_profiles(name)
            .map(brightfield_engine::ColumnProfile::expand_struct_fields)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let layer_profiles: &[brightfield_engine::ColumnProfile] = expanded_layer.as_slice();
    let is_countries_join = !is_held_layer
        && is_countries_join_table(active_table.as_deref(), charts.shelf.held_label.as_deref());
    let facts = charts.doc.column_facts();
    let col_marks = layer_column_marks(
        layer_profiles,
        is_held_layer,
        is_countries_join,
        facts.as_ref(),
        charts.doc.catalogue(),
    );
    band.set_column_marks(col_marks);
    let settings = hero_axis_settings(&charts.doc, active_layer, &channels, layer_profiles, None)
        .unwrap_or_default();
    charts.doc.axis_row_values = crate::app::AxisRowValues::from_settings(&settings);
    band.set_settings(settings);
    // The cell says *preview* while the chart document draws a column it has
    // not kept, and only then: the document's preview is the one record of it.
    match charts.doc.shelf_preview() {
        Some((channel, column)) => band.set_preview(channel, column),
        None => band.clear_preview(),
    }
    let drawn = band.show(&mut child, mode);
    if drawn.clicked.is_some() {
        ui.ctx().request_repaint();
    }
    charts.shelf.drawn = Some(drawn);
    // The axes are targets for the rest of this frame; `draw` clears the flag at
    // the head of the next.
    charts.doc.axis_targets_live = true;
    let open_channel = charts.shelf.list_state.map(|s| s.channel);
    charts.doc.colour_list_open = open_channel == Some(ShelfChannel::Colour);
    charts.doc.axis_list_open = match open_channel {
        Some(ShelfChannel::X) => Some(brightfield_render::channel::Channel::X),
        Some(ShelfChannel::Y) => Some(brightfield_render::channel::Channel::Y),
        _ => None,
    };
    charts.doc.shelf_list_state = charts.shelf.list_state;
    charts.doc.shelf_holds_keys = charts.shelf.holds;
    charts.shelf.tile = title.to_string();
    egui::Rect::from_min_max(egui::pos2(body.left(), body.top() + height), body.max)
}

/// What the hero's plot takes on the shelf's channels, read from the live spec
/// at the path the composition placed the hero at.
/// The hero's plot, as an index into the page's plots: the first the page
/// composes, which is the plot the band reads its channels from and the plot a
/// column the shelf's list previews or keeps is put on.
pub(crate) const HERO_PLOT: usize = 0;

pub(crate) fn hero_shelf_channels(doc: &ChartDoc) -> Option<ShelfChannels> {
    hero_shelf_channels_for_layer(doc, 0)
}

pub(super) fn hero_shelf_channels_for_layer(doc: &ChartDoc, layer: usize) -> Option<ShelfChannels> {
    page_shelf_channels_for_layer(doc.live_dashboard()?, &doc.composed, layer)
}

/// Add the column `value` puts on its axis to `on`, in lower case: the column
/// itself, the one a bin cuts or a summary reads, or the one a transform or a
/// SQL expression is of. A transform of several columns adds none of them,
/// since its axis pictures none, and a bin of several adds its own text.
/// `param` gives the column a parameter names now.
fn axis_columns(
    value: &SpecValue,
    param: &dyn Fn(&str) -> Option<String>,
    on: &mut BTreeSet<String>,
) {
    match value {
        SpecValue::String(column)
        | SpecValue::Aggregate {
            column: Some(column),
            ..
        } => {
            on.insert(column.to_ascii_lowercase());
        }
        SpecValue::Bin { operand, .. } => {
            let operand = match operand {
                BinOperand::Expression(sql) => {
                    BinOperand::Expression(with_param_columns(sql, param))
                }
                BinOperand::Column(_) => operand.clone(),
            };
            on.insert(bin_source_column(&operand).to_ascii_lowercase());
        }
        SpecValue::Transform(computed) => {
            let mut read = BTreeSet::new();
            computed_columns(&computed.expr, param, &mut read);
            if read.len() == 1 {
                on.append(&mut read);
            }
        }
        _ => {}
    }
}

/// The columns a computed channel is of, in lower case, through the transforms
/// it nests, with a SQL expression of several columns as its own text.
/// The columns a window is ordered or split by are not on the axis.
fn computed_columns(
    expr: &ChannelExpr,
    param: &dyn Fn(&str) -> Option<String>,
    on: &mut BTreeSet<String>,
) {
    match expr {
        ChannelExpr::Column(column) => {
            on.insert(column.to_ascii_lowercase());
        }
        ChannelExpr::Sql(sql) => {
            let operand = BinOperand::Expression(with_param_columns(&sql.text, param));
            on.insert(bin_source_column(&operand).to_ascii_lowercase());
        }
        ChannelExpr::Call(call) => {
            for arg in &call.args {
                computed_columns(arg, param, on);
            }
        }
        ChannelExpr::ColumnParam(name) => {
            on.extend(param(&name.0).map(|column| column.to_ascii_lowercase()));
        }
        ChannelExpr::Literal(_) | ChannelExpr::Param(_) => {}
    }
}

/// `sql` with each `$$name` that `param` gives a column for written as that
/// column, quoted.
fn with_param_columns(sql: &str, param: &dyn Fn(&str) -> Option<String>) -> String {
    let mut pieces = sql.split("$$");
    let mut out = pieces.next().unwrap_or_default().to_string();
    for piece in pieces {
        let end = piece
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(piece.len());
        let (name, rest) = piece.split_at(end);
        match param(name) {
            Some(column) => out.push_str(&format!("\"{}\"", column.replace('"', "\"\""))),
            None => out.push_str(&format!("$${name}")),
        }
        out.push_str(rest);
    }
    out
}

/// Whether `table`, as a mark's `from:` holds it, is a name the page made for
/// the held table `held`: the one a data file is opened under, or the view that
/// derives columns beside the table's own.
fn names_held_table(table: &str, held: &str) -> bool {
    table == crate::data_file::SOURCE || crate::chart_kinds::is_derived_source_of(table, held)
}

/// Compare two filesystem paths after resolving symlinks where possible, falling back to
/// lexical absolute paths so `/var` and `/private/var` on macOS agree.
fn same_file_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| {
        p.canonicalize()
            .ok()
            .or_else(|| std::path::absolute(p).ok())
    };
    matches!((norm(a), norm(b)), (Some(left), Some(right)) if left == right)
}

/// Whether `sql` has a `FROM` clause naming `table` (double-quoted or unquoted, case-insensitive),
/// skipping single-quoted string literals and `--` line comments.
fn sql_reads_from(sql: &str, table: &str) -> bool {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < bytes.len() && bytes[i] == b'\'' {
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'f' | b'F'
                if (i == 0 || !is_ident(bytes[i - 1]))
                    && i + 4 <= bytes.len()
                    && bytes[i..i + 4].eq_ignore_ascii_case(b"from")
                    && (i + 4 == bytes.len() || !is_ident(bytes[i + 4])) =>
            {
                let mut j = i + 4;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let start = j + 1;
                    j = start;
                    while j < bytes.len() {
                        if bytes[j] == b'"' {
                            if j + 1 < bytes.len() && bytes[j + 1] == b'"' {
                                j += 2;
                                continue;
                            }
                            let unescaped = sql[start..j].replace("\"\"", "\"");
                            if unescaped.eq_ignore_ascii_case(table) {
                                return true;
                            }
                            break;
                        }
                        j += 1;
                    }
                } else {
                    let start = j;
                    while j < bytes.len() && is_ident(bytes[j]) {
                        j += 1;
                    }
                    if j > start && sql[start..j].eq_ignore_ascii_case(table) {
                        return true;
                    }
                }
                i += 4;
            }
            _ => i += 1,
        }
    }
    false
}

/// Whether the `data:` source named `source_name` in `spec` is actually backed by `held_file`
/// (either directly as a `file:` entry, through the lone-file cast view `opened` over
/// `opened_rows`, or through a derived view `<table>_derived` over the held source).
fn source_backs_held_file(
    spec: &brightfield_spec::ast::Spec,
    base_dir: Option<&std::path::Path>,
    source_name: &str,
    held_label: Option<&str>,
    held_file: &std::path::Path,
) -> bool {
    use brightfield_spec::ast::DataSourceKind;
    let Some((_, entry)) = spec
        .data
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(source_name))
    else {
        return true;
    };
    match &entry.kind {
        DataSourceKind::File(path) => {
            let p = std::path::Path::new(path);
            let resolved = if p.is_absolute() {
                p.to_path_buf()
            } else {
                base_dir.map_or_else(|| p.to_path_buf(), |base| base.join(p))
            };
            same_file_path(&resolved, held_file)
        }
        DataSourceKind::Query(sql) | DataSourceKind::Shorthand(sql) => {
            if source_name.eq_ignore_ascii_case(crate::data_file::SOURCE)
                && sql_reads_from(sql, crate::data_file::ROWS)
                && spec
                    .data
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case(crate::data_file::ROWS))
            {
                return source_backs_held_file(
                    spec,
                    base_dir,
                    crate::data_file::ROWS,
                    held_label,
                    held_file,
                );
            }
            if let Some(h) = held_label.filter(|h| {
                crate::chart_kinds::is_derived_source_of(source_name, h) && sql_reads_from(sql, h)
            }) {
                return source_backs_held_file(spec, base_dir, h, held_label, held_file);
            }
            false
        }
        _ => false,
    }
}

/// The editable layers of the hero plot, or empty when the hero has no
/// editable live plot (e.g. a plot from a named chart or a still chart).
///
/// Each layer's table is resolved through `spec.params`
/// ([`brightfield_spec::ast::declared_table`]), so a mark whose `from:` names a
/// parameter (`from: $data`) reports the table that parameter points to.
pub(super) fn hero_shelf_layers(doc: &ChartDoc) -> Vec<ShelfLayer> {
    let Some(live) = doc.live_dashboard() else {
        return Vec::new();
    };
    let Some(path) = doc.composed.plots.get(HERO_PLOT).map(|p| &p.path) else {
        return Vec::new();
    };
    if live.is_named_chart_path(path) {
        return Vec::new();
    }
    let spec = live.spec();
    let Some(plot) = brightfield_spec::edit::plot_at_path(spec, path) else {
        return Vec::new();
    };
    shelf_layers(plot)
        .into_iter()
        .map(|mut layer| {
            layer.table = layer
                .table
                .map(|t| brightfield_spec::ast::declared_table(&t, &spec.params).to_string());
            layer
        })
        .collect()
}

/// [`hero_shelf_channels_for_layer`], read from the page `live` and `composed`
/// draw: the page drawn, or the kept page a shelf preview replaced.
pub(super) fn page_shelf_channels_for_layer(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    layer: usize,
) -> Option<ShelfChannels> {
    let path = &composed.plots.get(HERO_PLOT)?.path;
    // A plot that comes from a named chart takes no edits here, so it offers no
    // shelf; an inline hero beside named charts still does.
    if live.is_named_chart_path(path) {
        return None;
    }
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, path)?;
    ShelfChannels::of_plot_layer(plot, layer)
}

/// What the hero's mark, axes and colour read on their settings lists, from the
/// live spec at the hero's path: the values the plot resolves to, with
/// `channels` saying what each axis holds, so a title can be told from the
/// column's own name. The mark's rows are read from `layer`'s marks.
///
/// The rows found by name are judged against the scales the hero was drawn
/// against, which the composed plot holds, so a row the render crate says does
/// not apply to the axis it drew carries its reason. Colour's are judged by the
/// same scales and by the marks the hero drew.
fn hero_axis_settings(
    doc: &ChartDoc,
    layer: usize,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
    preferences: Option<&std::collections::BTreeMap<String, crate::column_record::Prefer>>,
) -> Option<ChannelSettings> {
    page_axis_settings(
        doc,
        doc.live_dashboard()?,
        &doc.composed,
        layer,
        channels,
        table,
        preferences,
    )
}

/// [`hero_axis_settings`], read from the page `live` and `composed` draw.
pub(super) fn page_axis_settings(
    doc: &ChartDoc,
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    layer: usize,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
    preferences: Option<&std::collections::BTreeMap<String, crate::column_record::Prefer>>,
) -> Option<ChannelSettings> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let (spec, plot_path) = match doc.pending_axis_row_spec(HERO_PLOT) {
        Some((pending_spec, pending_path)) => (pending_spec, pending_path),
        None => (live.spec(), hero.path.as_str()),
    };
    let plot = brightfield_spec::edit::plot_at_path(spec, plot_path)?;
    // Colour's auto pivot is read from the whole table's profile of its column.
    let moments = match &channels.colour {
        Binding::Column(name) => {
            crate::shelf_edit::find_column(table, name).and_then(|p| p.moments.as_ref())
        }
        _ => None,
    };
    // The format the rule gives each axis's column from its type, which a format row
    // holding exactly it reads as auto.
    let (x, y) = doc.rule_formats(HERO_PLOT, layer, plot, channels);
    let (x_col, y_col) = doc.rule_columns(HERO_PLOT, layer, plot, channels);
    let facts = doc.column_facts();
    let x_prefer = x_col.as_deref().and_then(|col| {
        let prefs = preferences?;
        let col_facts = facts.get(col)?;
        let kind = crate::column_format::FormatKind::of_storage(&col_facts.storage)?;
        let current_prefer = prefs.get(col).and_then(|p| kind.of(p));
        Some((col, kind, current_prefer))
    });
    let y_prefer = y_col.as_deref().and_then(|col| {
        let prefs = preferences?;
        let col_facts = facts.get(col)?;
        let kind = crate::column_format::FormatKind::of_storage(&col_facts.storage)?;
        let current_prefer = prefs.get(col).and_then(|p| kind.of(p));
        Some((col, kind, current_prefer))
    });
    Some(
        ChannelSettings::of_plot_profiled(
            spec,
            plot,
            plot_path,
            channels,
            &hero.scales,
            &hero.marks,
            moments,
        )
        .with_mark_layer(plot, layer, &hero.scales)
        .with_columns_counted(plot, layer, table)
        .with_rule_formats(x.as_deref(), y.as_deref())
        .with_preference_offers(x_prefer, y_prefer)
        .with_rows_past(hero.rows_past),
    )
}

/// Every Mosaic mark judged against the hero plot's active layer's channels,
/// column types and projection, for the mark cell's list.
fn hero_offered_marks_for_layer(
    doc: &ChartDoc,
    layer: usize,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    page_offered_marks_for_layer(doc.live_dashboard()?, &doc.composed, layer, table)
}

/// [`hero_offered_marks_for_layer`], read from the page `live` and `composed`
/// draw.
fn page_offered_marks_for_layer(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    layer: usize,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, &hero.path)?;
    Some(crate::shelf::offer_marks_for_layer(plot, layer, table))
}

/// Profile a single Parquet, CSV, or JSON table file through DuckDB so the
/// shelf can seed a new layer's initial mark and list its columns with types
/// and numeric rugs.
fn profile_layer_file(
    table_name: &str,
    path: &std::path::Path,
) -> Result<Vec<brightfield_engine::ColumnProfile>, String> {
    let mut spec = brightfield_spec::ast::Spec {
        meta: None,
        config: brightfield_spec::ast::Config::default(),
        data: Default::default(),
        params: Default::default(),
        plot_defaults: brightfield_spec::ast::PlotDefaults::default(),
        root: None,
    };
    spec.data.insert(
        table_name.to_string(),
        brightfield_spec::ast::DataSource {
            kind: brightfield_spec::ast::DataSourceKind::File(path.to_string_lossy().into_owned()),
            extras: Default::default(),
        },
    );
    let analysis = brightfield_spec::analysis::analyse_spec(&spec).map_err(|e| e.to_string())?;
    let loaded = brightfield_engine::Engine::new()
        .load_spec(spec, analysis, path.parent())
        .map_err(|e| e.to_string())?;
    match loaded.session.profile_source(table_name) {
        brightfield_engine::ProfileOutcome::Profiled { columns, .. } => Ok(columns),
        brightfield_engine::ProfileOutcome::Failed(reason) => Err(reason),
        brightfield_engine::ProfileOutcome::Unsupported => {
            Err(format!("{table_name} cannot be profiled as a table"))
        }
    }
}

/// Convert a layer table's column profiles into shelf [`ListColumn`] entries,
/// expanding profiled `STRUCT` columns into their leaf fields and excluding
/// internal staging lineage metadata columns.
fn list_columns_from_profiles(profiles: &[brightfield_engine::ColumnProfile]) -> Vec<ListColumn> {
    brightfield_engine::ColumnProfile::expand_struct_fields(profiles)
        .into_iter()
        .filter(|p| {
            !brightfield_ossie::LINEAGE
                .iter()
                .any(|lineage| lineage.eq_ignore_ascii_case(&p.name))
        })
        .map(|p| ListColumn {
            name: p.name,
            kind: p.type_name,
            moments: p.moments,
        })
        .collect()
}

impl MeridianApp {
    /// Load the page the chart's shelf draws (a column under the list's cursor or a chip's, a
    /// column kept, a typed settings row) on a worker, drawing the page the window has until it
    /// lands (`ChartDoc::poll_shelf_load`). A page's load opens a DuckDB session over the chart's
    /// data and runs every mark, which over a file of thousands of rows held the window's thread
    /// long enough for macOS to show the wait cursor on each column changed.
    ///
    /// `main` turns it on. It is off by default so a suite that previews or keeps a column in
    /// one frame reads the page in the next without waiting on a thread.
    #[must_use]
    pub fn loading_shelf_pages_on_a_worker(mut self) -> Self {
        self.shelf_pages_on_a_worker = true;
        self
    }

    /// [`Self::loading_shelf_pages_on_a_worker`] for a window already built, or `false` to load
    /// them on the window's thread again.
    pub fn set_loading_shelf_pages_on_a_worker(&mut self, on: bool) {
        self.shelf_pages_on_a_worker = on;
    }

    /// **Take back the last column kept from the shelf**, from whichever way
    /// `undo` was asked: the key with the pane or the band holding the keys,
    /// the list's `u` or `⌘Z`, or a click on the status band.
    ///
    /// The page is redrawn by [`ChartDoc::undo_shelf_edit`]; what it leaves for
    /// the window is the band, whose cells read the channels the spec binds
    /// and so name the column taken back to, and an open list, whose cursor
    /// goes to the column its channel holds again. Returns whether an edit was
    /// taken back.
    pub(super) fn shelf_undo(&mut self) -> bool {
        if self.charts.doc.undo_shelf_edit().is_none() {
            return false;
        }
        self.settle_started_change();
        self.rebind_shelf();
        true
    }

    /// Whether the shelf can offer `+ Add layer`: an editable live hero plot is
    /// on the canvas (not the unpicked four-square) and the open Protocol holds
    /// at least one table, the chart's own included.
    pub(super) fn can_add_layer(&self) -> bool {
        if self.front_door_is_live()
            || self.model.is_some()
            || self.tiles.is_some()
            || self.four_square_shown().is_some()
        {
            return false;
        }
        if hero_shelf_channels(&self.charts.doc).is_none() {
            return false;
        }
        let has_dir = self.protocol.doc.model.source().is_some()
            || self.protocol.doc.model.manifest_dir().is_some();
        if !has_dir {
            return false;
        }
        !self.protocol.doc.model.tables().is_empty()
    }

    /// The held table's name.
    pub(super) fn held_label(&self) -> Option<&str> {
        let model = &self.protocol.doc.model;
        model.table().and_then(|id| model.label_of(id))
    }

    /// Whether a layer whose mark reads `table` reads the held table: by its
    /// label, by a name the page gives it ([`names_held_table`]), or by naming
    /// no table.
    fn reads_held_table(&self, table: Option<&str>) -> bool {
        table.is_none_or(|t| {
            self.held_label()
                .is_some_and(|h| t.eq_ignore_ascii_case(h) || names_held_table(t, h))
        })
    }

    /// Whether a layer whose mark reads `table` has the held table's columns: it
    /// reads the held table, or the join of it to the countries a map draws,
    /// which keeps every column.
    fn holds_held_columns(&self, table: Option<&str>) -> bool {
        self.reads_held_table(table) || is_countries_join_table(table, self.held_label())
    }

    /// Whether a mark that reads `table` draws the held table's rows: it has
    /// their columns, or reads them through a step waiting to be saved.
    fn draws_held_table(&self, table: Option<&str>) -> bool {
        self.holds_held_columns(table)
            || table
                .zip(self.held_label())
                .is_some_and(|(t, held)| self.charts.doc.waiting_step_reads_table(t, held))
    }

    /// **Whether the chart's rows are another table's than the held one**: its
    /// rows are those of the mark `LiveDashboard::rows_mark` names, which may
    /// read another table of the Protocol, or read something else while a
    /// later mark draws the held table
    /// (`a_chart_whose_rows_are_another_tables_lists_none_beneath` in
    /// `tests/chart_screen.rs`).
    ///
    /// A name the chart file gives a query of its own is judged by the tables
    /// that query reads. Rows written on the mark itself are no table's, so they
    /// count as another's too. A chart that reads neither the held table nor
    /// another of the Protocol's is not judged: it may read the held table under
    /// a name this cannot match.
    pub(super) fn lists_another_tables_rows(&self) -> bool {
        use brightfield_spec::ast::{declared_table, DataSourceKind, Mark, MarkData};
        let Some(live) = self.charts.doc.live_dashboard() else {
            return false;
        };
        let spec = live.spec();
        let marks = brightfield_sql::collect_marks(spec);
        let table_of = |mark: &Mark| match mark.data.as_ref() {
            Some(MarkData::From { source, .. }) => {
                Some(declared_table(source, &spec.params).to_string())
            }
            _ => None,
        };
        let Some(rows_mark) = marks.get(live.rows_mark()) else {
            return false;
        };
        let Some(listed) = table_of(rows_mark) else {
            return matches!(rows_mark.data, Some(MarkData::Inline(_)));
        };
        let mut reads = match spec.data.get(&listed).map(|entry| &entry.kind) {
            Some(DataSourceKind::Shorthand(sql) | DataSourceKind::Query(sql)) => {
                crate::protocol_panels::query_tables(sql)
            }
            _ => Vec::new(),
        };
        reads.push(listed);
        if reads.iter().any(|t| self.draws_held_table(Some(t))) {
            return false;
        }
        let model = &self.protocol.doc.model;
        model.tables().into_iter().any(|(id, label, _)| {
            model.table() != Some(&id) && reads.iter().any(|t| label.eq_ignore_ascii_case(t))
        }) || marks
            .iter()
            .filter_map(|mark| table_of(mark))
            .any(|table| self.draws_held_table(Some(&table)))
    }

    /// The columns of the held table the hero's plot puts on x or y, in lower
    /// case, in any of its marks that read that table: a plot of two marks has
    /// two layers, each with columns of its own
    /// (`a_column_any_mark_puts_on_an_axis_is_not_a_linked_chart` in
    /// `tests/chart_screen.rs`). A chart whose marks name the table some other
    /// way answers for the table its first layer reads. Read from the plot, so
    /// one a dashboard names from a chart file, which the shelf does not edit,
    /// is answered for too.
    pub(super) fn held_axis_columns(&self) -> BTreeSet<String> {
        let mut on = BTreeSet::new();
        let doc = &self.charts.doc;
        let (Some(live), Some(hero)) = (doc.live_dashboard(), doc.composed.plots.get(HERO_PLOT))
        else {
            return on;
        };
        let spec = live.spec();
        let Some(plot) = brightfield_spec::edit::plot_at_path(spec, &hero.path) else {
            return on;
        };
        let mut layers = shelf_layers(plot);
        for layer in &mut layers {
            layer.table = layer
                .table
                .take()
                .map(|t| brightfield_spec::ast::declared_table(&t, &spec.params).to_string());
        }
        let reads_held = |layer: &ShelfLayer| self.draws_held_table(layer.table.as_deref());
        let named = layers.iter().any(reads_held);
        let lower = |layer: &ShelfLayer| layer.table.as_deref().map(str::to_ascii_lowercase);
        let first = layers.first().and_then(lower);
        let marks = crate::shelf_edit::marks_of(plot);
        let param = |name: &str| match live.param_value(name) {
            Some(SpecValue::String(column)) => Some(column.clone()),
            _ => None,
        };
        for layer in &layers {
            if !(reads_held(layer) || !named && lower(layer) == first) {
                continue;
            }
            for mark in layer.mark_ordinals.iter().filter_map(|&at| marks.get(at)) {
                for channel in ["x", "x1", "x2", "y", "y1", "y2"] {
                    if let Some(ValueOrParamRef::Value(value)) = mark.options.get(channel) {
                        axis_columns(value, &param, &mut on);
                    }
                }
            }
        }
        on
    }

    /// The name the hero plot's marks read the table `label` by, or `None` where
    /// no layer reads it. It is `label` itself, or for the held table the name
    /// the page gives it ([`names_held_table`]). A mark whose `from:` names a
    /// parameter (`from: $data`) is matched and returned by the table that
    /// parameter declares ([`hero_shelf_layers`]).
    fn name_on_chart(&self, label: &str) -> Option<String> {
        let held = self
            .held_label()
            .is_some_and(|h| h.eq_ignore_ascii_case(label));
        hero_shelf_layers(&self.charts.doc)
            .into_iter()
            .filter_map(|layer| layer.table)
            .find(|t| t.eq_ignore_ascii_case(label) || (held && names_held_table(t, label)))
    }

    /// Whether the shelf's currently active layer reads the held table (or names no explicit
    /// `from:` table) and its declared source actually resolves to the held table's file. Unlike
    /// `active_layer_profiles()`, which falls back to `(held, true)` when another layer's source
    /// cannot be profiled, and unlike a name-only `opened` check, this verifies the source entry
    /// in `spec.data` against [`Self::column_record_file`]
    /// (`second_layer_reading_another_table_offers_nothing_when_its_profiles_are_unavailable`,
    /// `second_layer_declaring_opened_for_another_file_offers_nothing`).
    pub(super) fn active_layer_reads_held_table(&self) -> bool {
        let layers = hero_shelf_layers(&self.charts.doc);
        let active = self
            .charts
            .shelf
            .active_layer
            .min(layers.len().saturating_sub(1));
        let layer_table = layers.get(active).and_then(|l| l.table.as_deref());
        if !self.reads_held_table(layer_table) {
            return false;
        }
        let Some(name) = layer_table else {
            return true;
        };
        let Some(held_file) = self.column_record_file() else {
            return false;
        };
        let Some(live) = self.charts.doc.live_dashboard() else {
            return false;
        };
        source_backs_held_file(
            live.spec(),
            live.base_dir(),
            name,
            self.held_label(),
            &held_file,
        )
    }

    /// The column profiles for the shelf's currently active layer: the held
    /// table's profiles when the active layer reads the held table (or has no
    /// named `from:` table), and the cached/lazily-profiled table profiles when
    /// the active layer reads another table.
    pub(super) fn active_layer_profiles(
        &mut self,
    ) -> (Vec<brightfield_engine::ColumnProfile>, bool) {
        let layers = hero_shelf_layers(&self.charts.doc);
        let active = self
            .charts
            .shelf
            .active_layer
            .min(layers.len().saturating_sub(1));
        let layer_table = layers.get(active).and_then(|l| l.table.as_deref());
        if self.reads_held_table(layer_table) {
            let held = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
            return (
                brightfield_engine::ColumnProfile::expand_struct_fields(held),
                true,
            );
        }
        if let Some(table_name) = layer_table.map(str::to_owned) {
            if let Some(profiles) = self.charts.doc.layer_table_profiles(&table_name) {
                return (
                    brightfield_engine::ColumnProfile::expand_struct_fields(profiles),
                    false,
                );
            }
            if let Some(source) = self.protocol.doc.model.source() {
                if source.name.eq_ignore_ascii_case(&table_name) {
                    return (
                        brightfield_engine::ColumnProfile::expand_struct_fields(&source.profiles),
                        false,
                    );
                }
            }
        }
        let held = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        (
            brightfield_engine::ColumnProfile::expand_struct_fields(held),
            true,
        )
    }

    /// Rebind the shelf to a keep that landed after its page loaded on a
    /// worker. The band and an open list take the channels, settings and marks
    /// of the page kept, which a preview asked for over the keep may have
    /// replaced on screen. The list's cursor goes to the column kept if it
    /// rested on the column held before; one the reader moved stays.
    pub(super) fn rebind_shelf_after_keep(&mut self) {
        let list_open = self.protocol.doc.model.column_list().is_some();
        if self.charts.shelf.band.is_none() && !list_open {
            return;
        }
        let layer = self.charts.shelf.active_layer;
        let channels = {
            let Some((live, composed)) = self.charts.doc.shelf_kept_page() else {
                return;
            };
            let Some(channels) = page_shelf_channels_for_layer(live, composed, layer) else {
                return;
            };
            channels
        };
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.set_channels(channels.clone());
        }
        if !list_open {
            return;
        }
        let (table_profiles, _) = self.active_layer_profiles();
        let prefs = self
            .active_layer_reads_held_table()
            .then(|| self.cached_column_preferences())
            .flatten();
        let Some((live, composed)) = self.charts.doc.shelf_kept_page() else {
            return;
        };
        let settings = page_axis_settings(
            &self.charts.doc,
            live,
            composed,
            layer,
            &channels,
            &table_profiles,
            prefs.as_deref(),
        );
        let marks = page_offered_marks_for_layer(live, composed, layer, &table_profiles);
        self.protocol
            .doc
            .model
            .rehold_column_list(channels, settings, marks);
    }

    /// Set the shelf band's cells, and an open list's cursor, to the channels
    /// the page drawn binds: what a page loaded by `u` or by the Versions panel
    /// leaves for the window, since the band reads what it was last given.
    pub(super) fn rebind_shelf(&mut self) {
        // This rebinds to any keep that landed too, so the next frame need not.
        self.charts.doc.take_shelf_keep_landed();
        let layers = hero_shelf_layers(&self.charts.doc);
        if !layers.is_empty() {
            self.charts.shelf.active_layer = self.charts.shelf.active_layer.min(layers.len() - 1);
        } else {
            self.charts.shelf.active_layer = 0;
        }
        let layer = self.charts.shelf.active_layer;
        let Some(channels) = hero_shelf_channels_for_layer(&self.charts.doc, layer) else {
            return;
        };
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.set_channels(channels.clone());
        }
        if self.protocol.doc.model.column_list().is_none() {
            return;
        }
        let (table_profiles, _) = self.active_layer_profiles();
        let prefs = self
            .active_layer_reads_held_table()
            .then(|| self.cached_column_preferences())
            .flatten();
        let settings = hero_axis_settings(
            &self.charts.doc,
            layer,
            &channels,
            &table_profiles,
            prefs.as_deref(),
        );
        let marks = hero_offered_marks_for_layer(&self.charts.doc, layer, &table_profiles);
        if let Some(settings) = settings {
            self.protocol.doc.model.set_column_list_settings(settings);
        }
        if let Some(marks) = marks {
            self.protocol.doc.model.set_column_list_marks(marks);
        }
        self.protocol.doc.model.rebind_column_list(channels);
    }

    /// Whether the hero's pane is the focused one — the pane the shelf band
    /// hangs in, and the situation `e` is taken in.
    pub(super) fn hero_has_focus(&self) -> bool {
        self.ws().focus() == Some(PaneKey::new(CHART))
    }

    /// **Give the shelf band and its list their keys**, ahead of every other
    /// bare key.
    ///
    /// Three levels, one a press. With the hero's pane focused, `e` — the
    /// registry's key for `set-channel` — hands the keys to the band; the band's
    /// own keys then open a cell, and a cell opens the list of that channel's
    /// columns as a card hung from it, which takes the keys from there. `Esc` steps back the
    /// same way: the list's query, the list, the band's cell, the band, then the
    /// pane. While the shelf holds them its bare keys are its own and no other
    /// handler sees them, so `x` opens the x cell and does not cycle the axis
    /// lock; with the pane holding them `x` is the axis lock's as before.
    ///
    /// **Why this runs before [`Self::overlay_open_keys`]**: `/` is the list's
    /// query and the registry's jump, and a space or a `?` typed into a query is
    /// text and not a palette or a help sheet.
    ///
    /// The shelf lets go where the pane does: another pane takes focus, the
    /// graph takes the canvas, or the frame before drew no band. **A press on
    /// the list's card is not another pane taking focus**, though the card may
    /// hang over one: a pane leaves a press on a layer drawn over it to that
    /// layer, so the hero's pane keeps the focus, which is how a click on a
    /// row reaches the list and keeps its column.
    ///
    /// What the list reported — a key's, or the pointer's on the frame before —
    /// is acted on here, on a frame with a key in it and on one without:
    /// [`Self::shelf_apply`].
    pub(super) fn shelf_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        let last = self.charts.shelf.drawn.take();
        let strip = self.charts.shelf.layer_strip.take();
        if let Some(strip) = strip {
            if strip.add_layer_clicked {
                self.open_add_layer_sheet(ctx);
                return;
            }
            if let Some(index) = strip.remove_layer {
                self.remove_shelf_layer(ctx, index);
                return;
            }
            if let Some(index) = strip.clicked_layer {
                self.select_shelf_layer(index);
                ctx.request_repaint();
            }
        }
        // A click on a cell opened it on the band, which is the same way in as
        // the key: the pane is focused, the band holds the keys, the list opens.
        if last.as_ref().is_some_and(|d| d.clicked.is_some()) {
            self.ws_mut().set_focus(PaneKey::new(CHART));
            self.charts.shelf.holds = true;
            self.shelf_sync_list();
        }
        // A click on a part of the chart opens the Change section on it. It is
        // taken whether or not a band was drawn, so a request made on a frame
        // the band was not drawn on is not held for a later one.
        if let Some(request) = self.charts.doc.take_part_request() {
            if last.is_some() {
                self.open_change(request);
            }
        }
        if graph_on_canvas || last.is_none() || !self.hero_has_focus() {
            self.shelf_release();
            // A chart that draws no band, such as one with no live spec behind
            // it, has no shelf for `e` to open, and `e` says so.
            let on_chart = self
                .situation()
                .selected
                .contains(&brightfield_keys::Selected::Chart);
            if on_chart
                && last.is_none()
                && self.hero_has_focus()
                && self.overlay.is_none()
                && !ctx.egui_wants_keyboard_input()
                && shelf_entry_key()
                    .is_some_and(|key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)))
            {
                self.refuse_key(ctx, "set-channel");
            }
            return;
        }
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        // The list and the band both leave this key to the window, whose sheet
        // it opens. The list's query and a typed row's field take it as text.
        if self.charts.shelf.holds
            && !self.shelf_takes_typing()
            && events.iter().any(crate::shelf::adds_a_layer)
        {
            ctx.input_mut(|i| i.events.retain(|e| !shelf_owns(e, false)));
            if self.open_add_layer_sheet(ctx) {
                self.answered(crate::shelf::ADD_LAYER);
            }
            return;
        }
        let mut owned = self.charts.shelf.holds;
        let mut at = 0;
        let mut fed = false;
        while at < events.len() {
            if self.protocol.doc.model.column_list().is_some() {
                let reports = self.protocol.doc.model.feed_column_list(&events[at..]);
                self.shelf_apply(ctx, reports);
                fed = true;
                break;
            }
            let event = &events[at];
            at += 1;
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            // `u` and `⌘Z` take back the last kept column from the band at any
            // level, with a cell open or none.
            if self.charts.shelf.holds && crate::shelf::undoes(*key, *modifiers) {
                owned = true;
                self.answered(crate::shelf::UNDO);
                self.shelf_undo();
                continue;
            }
            if !modifiers.is_none() {
                continue;
            }
            if self.charts.shelf.holds {
                owned = true;
                self.shelf_band_key(*key, *modifiers);
            } else if shelf_entry_key() == Some(*key) {
                self.charts.shelf.holds = true;
                owned = true;
                self.answered("set-channel");
            }
        }
        // A frame with no key for the list still carries what the pointer
        // did to it on the frame before: a row moved over, a row clicked.
        if !fed && self.protocol.doc.model.column_list().is_some() {
            let reports = self.protocol.doc.model.feed_column_list(&[]);
            if !reports.is_empty() {
                self.shelf_apply(ctx, reports);
                ctx.request_repaint();
            }
        }
        if owned {
            let typing = self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing);
            // egui reads `Tab` at the head of a pass, before any code of ours
            // runs, as a request to move focus to the next widget that takes
            // it. A key the shelf owns must not also be that: the widget that
            // took focus would hold the keyboard, `egui_wants_keyboard_input`
            // would answer for it, and the next `j` would reach no list. The
            // request is withdrawn here, ahead of the pass's widgets.
            if events.iter().any(is_bare_tab) {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            ctx.input_mut(|i| i.events.retain(|e| !shelf_owns(e, typing)));
        }
    }

    /// A bare key while the band has the keys and no list is open.
    ///
    /// `Esc` with no cell open hands the keys back to the pane, which is the
    /// level the band's own `back-out-of-shelf` has no cell left to leave.
    fn shelf_band_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        if key == egui::Key::Escape && band.active().is_none() {
            self.charts.shelf.holds = false;
            self.answered("back-out-of-shelf");
            return;
        }
        band.press(key, modifiers);
        self.shelf_sync_list();
    }

    /// Open the list of the band's open cell, or close it where no
    /// cell is open. Switching onto a different cell drops any standing shelf
    /// preview first so settings and mark availability are always judged
    /// against the kept plot rather than another cell's preview.
    fn shelf_sync_list(&mut self) {
        let Some(active) = self.charts.shelf.band.as_ref().map(|b| b.active()) else {
            return;
        };
        match active {
            Some(channel) => {
                let open = self.protocol.doc.model.column_list().map(|l| l.channel());
                if open != Some(channel) {
                    self.charts.doc.drop_shelf_preview();
                    let layer = self.charts.shelf.active_layer;
                    if let Some(channels) = hero_shelf_channels_for_layer(&self.charts.doc, layer) {
                        if let Some(band) = self.charts.shelf.band.as_mut() {
                            band.set_channels(channels);
                        }
                    }
                    let channels = self
                        .charts
                        .shelf
                        .band
                        .as_ref()
                        .expect("band checked above")
                        .channels()
                        .clone();
                    let (table_profiles, is_held) = self.active_layer_profiles();
                    if is_held {
                        self.protocol.doc.model.open_column_list(
                            &self.charts.shelf.tile,
                            channel,
                            channels.clone(),
                        );
                    } else {
                        let list_cols = list_columns_from_profiles(&table_profiles);
                        let layers = hero_shelf_layers(&self.charts.doc);
                        let heading = layers
                            .get(layer)
                            .and_then(|l| l.table.as_deref())
                            .unwrap_or(&self.charts.shelf.tile)
                            .to_string();
                        self.protocol.doc.model.open_column_list_with_columns(
                            &heading,
                            channel,
                            channels.clone(),
                            list_cols,
                        );
                    }
                    let active_table = hero_shelf_layers(&self.charts.doc)
                        .get(layer)
                        .and_then(|l| l.table.clone());
                    let is_countries_join = !is_held
                        && is_countries_join_table(active_table.as_deref(), self.held_label());
                    let facts = self.charts.doc.column_facts();
                    let col_marks = layer_column_marks(
                        &table_profiles,
                        is_held,
                        is_countries_join,
                        facts.as_ref(),
                        self.charts.doc.catalogue(),
                    );
                    self.protocol
                        .doc
                        .model
                        .set_column_list_column_marks(col_marks);
                    let prefs = self
                        .active_layer_reads_held_table()
                        .then(|| self.cached_column_preferences())
                        .flatten();
                    let settings = hero_axis_settings(
                        &self.charts.doc,
                        layer,
                        &channels,
                        &table_profiles,
                        prefs.as_deref(),
                    );
                    let marks =
                        hero_offered_marks_for_layer(&self.charts.doc, layer, &table_profiles);
                    if let Some(settings) = settings {
                        self.protocol.doc.model.set_column_list_settings(settings);
                    }
                    if let Some(marks) = marks {
                        self.protocol.doc.model.set_column_list_marks(marks);
                    }
                }
            }
            None => self.protocol.doc.model.close_column_list(),
        }
    }

    /// **Act on what the list decided**, by its keys or by the pointer.
    ///
    /// - The cursor moved to a column: the hero is drawn with it on the open
    ///   cell's channel, as a preview ([`ChartDoc::preview_shelf_column`]),
    ///   and the window is not marked unsaved. Of the moves in one batch only
    ///   the last is drawn, so a key held down loads the page once a frame and
    ///   not once a row.
    /// - A column kept, by `Enter` or a click: it is kept
    ///   ([`ChartDoc::keep_shelf_column`]), which joins its edits to the edits
    ///   Save writes; the list closes and the band keeps the keys, as the cell
    ///   is left with its column chosen.
    /// - `Esc` out of the list: the preview is backed out of, and the hero is
    ///   drawn as it was kept; the list closes and the band's cell with it.
    /// - Another channel named, by letter or by `h` `l`: the preview, which
    ///   belongs to the cell it was made in, is backed out of, and that cell
    ///   opens.
    /// - `u`, or `⌘Z` from the query: the preview is backed out of and the last
    ///   kept column is taken back ([`Self::shelf_undo`]); the list stays open
    ///   with its cursor on the column the channel holds again.
    /// - `Tab`, or a click on the tab's word, turned the list to the channel's
    ///   settings or to what is set on the chart: the preview is backed out of,
    ///   and the rows read the chart as it was kept.
    /// - A typed settings row's field holds a value (the title's words, a tick
    ///   count): the hero is drawn with it as a preview
    ///   ([`ChartDoc::preview_axis_row`]), and of the previews in one batch the
    ///   last is the one drawn; the field emptied, refused or dropped by `Esc`
    ///   backs the preview out, and `Enter` keeps the value as a step is kept.
    fn shelf_apply(&mut self, ctx: &egui::Context, reports: Vec<ListReport>) {
        if self.charts.shelf.band.is_none() {
            return;
        }
        let layer = self.charts.shelf.active_layer;
        let (table, _) = self.active_layer_profiles();
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        let mut moved: Option<(ShelfChannel, String)> = None;
        // Whether the batch leaves the list closed — the last report that
        // decides it wins. Closed once the batch is read, because the profile
        // the columns are checked against is borrowed from the same model.
        let mut close = false;
        // Whether the batch asked to take back the last kept column, done once
        // the batch is read for the reason `close` is.
        let mut undo = false;
        // Whether a settings row was written, so the open list reads the chart as
        // it is now.
        let mut rewrote = false;
        // The last typed-row preview of the batch: `Some(None)` takes the preview
        // back, `None` leaves the page as it is.
        let mut previewed: Option<Option<RowEdit>> = None;
        // An accepted offer beneath the format row to keep the axis format as
        // the column's recorded preference.
        let mut prefer_format: Option<crate::shelf::FormatPreferenceOffer> = None;
        for report in reports {
            match report {
                ListReport::Moved(column) => {
                    previewed = None;
                    moved = band.active().map(|channel| (channel, column));
                }
                ListReport::Kept(column) => {
                    moved = None;
                    if let Some(channel) = band.active() {
                        if channel == ShelfChannel::Mark {
                            if let Some(kind) =
                                brightfield_spec::vocab::MarkKind::from_wire(&column)
                            {
                                self.charts
                                    .doc
                                    .keep_shelf_mark_layer(HERO_PLOT, layer, kind, &table);
                            }
                        } else {
                            self.charts.doc.keep_shelf_column_layer(
                                HERO_PLOT, layer, channel, &column, &table,
                            );
                        }
                    }
                    band.leave();
                    close = true;
                }
                ListReport::BackedOut => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.leave();
                    close = true;
                }
                ListReport::GoTo(channel) | ListReport::Beside(channel) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.activate(channel);
                    close = false;
                }
                ListReport::Undo => {
                    moved = None;
                    undo = true;
                }
                // A preview belongs to the columns: turned to the settings or
                // set tab, the chart is drawn as it was kept, and those tabs
                // read that chart. Turned back, the list reports the column its
                // cursor lands on, which is drawn as a preview as any move is.
                ListReport::Turned(ListTab::Settings | ListTab::Set) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                }
                ListReport::Turned(ListTab::Columns) => {}
                // A settings row stepped, clicked or put back to auto: written to
                // the plot and drawn at once. The list is handed the rows again
                // once the batch is read, below.
                ListReport::Set(edit) => {
                    moved = None;
                    previewed = None;
                    rewrote |= self
                        .charts
                        .doc
                        .set_axis_row_layer(HERO_PLOT, layer, &edit, &table);
                }
                // A typed row's field holds a value: drawn, not kept. Of the
                // previews in one batch only the last is drawn, as of the moves.
                ListReport::Preview(edit) => {
                    moved = None;
                    previewed = Some(edit);
                }
                // The status band derives its refusal line each frame from the
                // open field's own refusal, so this report only drops any
                // standing preview.
                ListReport::Refused(_) => {
                    moved = None;
                    previewed = Some(None);
                }
                ListReport::PreferFormat(offer) => {
                    moved = None;
                    previewed = None;
                    prefer_format = Some(offer);
                }
            }
        }
        match previewed {
            Some(Some(edit)) => {
                self.charts
                    .doc
                    .preview_axis_row_layer(HERO_PLOT, layer, &edit, &table);
            }
            Some(None) => {
                self.charts.doc.drop_shelf_preview();
            }
            None => {}
        }
        if let Some((channel, column)) = moved {
            if channel == ShelfChannel::Mark {
                if let Some(kind) = brightfield_spec::vocab::MarkKind::from_wire(&column) {
                    self.charts
                        .doc
                        .preview_shelf_mark_layer(HERO_PLOT, layer, kind, &table);
                }
            } else {
                self.charts
                    .doc
                    .preview_shelf_column_layer(HERO_PLOT, layer, channel, &column, &table);
            }
        }
        if undo {
            self.shelf_undo();
        }
        if rewrote {
            self.rebind_shelf();
        }
        if let Some(offer) = prefer_format {
            self.keep_axis_format_preference(ctx, offer);
        }
        if close {
            self.protocol.doc.model.close_column_list();
        }
    }

    /// Hand every key back to the pane: the band's cell closes, its list closes,
    /// a column it was previewing is backed out of, and the band lets go.
    pub(super) fn shelf_release(&mut self) {
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.leave();
        }
        // A column the list drew and nobody kept goes with the list, unless
        // a benchmark installed it and is waiting for its worker to settle.
        #[cfg(feature = "bench-hooks")]
        let pinned_by_bench = self.charts.doc.bench_preview_pinned();
        #[cfg(not(feature = "bench-hooks"))]
        let pinned_by_bench = false;
        // This runs each frame the chart is not in focus, so what the Change
        // section is drawing stays; the shelf's own goes while it has the keys.
        if !pinned_by_bench && (self.charts.change.is_none() || self.charts.shelf.holds) {
            self.charts.doc.drop_shelf_preview();
        }
        if self.charts.shelf.holds {
            self.charts.shelf.holds = false;
            self.protocol.doc.model.close_column_list();
        }
        self.charts.doc.set_shelf_refusal(None);
    }

    /// **Hang the shelf's list from its open cell as a card.**
    ///
    /// The list is drawn in one place however the rails are set: a card,
    /// [`crate::shelf::CARD_WIDTH`] wide, hung from the open cell over the plot
    /// ([`crate::protocol::ProtocolModel::show_column_list_card`]). It is kept
    /// inside the window above the status band, and
    /// [`crate::shelf::card_placement`] gives its list at least
    /// [`crate::shelf::CARD_MIN_LIST_HEIGHT`] where the window has it, so a
    /// long spine or a cell low in the window cannot leave the list with no
    /// row to click. No rail takes the focus: the hero's pane keeps it.
    ///
    /// Drawn after the panes, over them, with the band's cells as this frame
    /// drew them. What the card decides is acted on with the keys', on the
    /// next frame: [`Self::shelf_apply`].
    pub(super) fn shelf_card(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        self.charts.shelf.card = None;
        if graph_on_canvas {
            return;
        }
        let Some(band) = self.charts.shelf.drawn.as_ref() else {
            return;
        };
        let mut bounds = ctx.content_rect();
        if let Some(status) = self.region_rect(brightfield_workbench::arrangement::STATUS_BAND) {
            bounds.max.y = bounds.max.y.min(status.top());
        }
        let allow_outside_close = !self.charts.shelf.opened_this_frame;
        self.charts.shelf.card = self.protocol.doc.model.show_column_list_card(
            ctx,
            &band.cells,
            bounds,
            self.mode,
            allow_outside_close,
        );
    }

    /// The card the shelf's list was drawn as on the last frame. `None` on a
    /// frame with no list open.
    #[must_use]
    pub fn shelf_card_drawn(&self) -> Option<&CardDrawn> {
        self.charts.shelf.card.as_ref()
    }

    /// **Give the Outline its `z` and a channel while a dashboard holds the
    /// canvas.**
    ///
    /// The Protocol grammar is fed while the graph is on the canvas (see the
    /// comment over that feed in [`Self::draw`]), and the Outline's rows answer
    /// in the Protocol context. So with the dashboard there, the Outline
    /// holding the keys — its pane focused, no list of the shelf's drawn in it,
    /// no overlay open and no widget typing — is fed the chord: `z`, then `x`,
    /// `y` or `c`, through [`crate::protocol::ProtocolModel::feed_column_chord`]. The rest of
    /// the grammar drives the graph, which is not on the canvas to be driven.
    ///
    /// The keys the chord takes are taken out of the frame's input, so the
    /// `x` after a `z` does not also cycle the axis lock. A `z` left pending
    /// when the Outline lets go of the keys is let go with them: the next
    /// letter typed elsewhere is not the chord's.
    pub(super) fn outline_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas {
            return;
        }
        if self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.front_door_is_live()
            || (self.versions_hold && self.versions_are_shown())
            || self.ws().focus() != Some(PaneKey::new(OUTLINE))
            || self.protocol.doc.model.column_list().is_some()
        {
            self.protocol.doc.model.drop_chord();
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
        let before_pick = self.protocol.doc.model.held_pick();
        let before_step = self.protocol.doc.model.picked_step().cloned();
        let taken: Vec<bool> = events
            .iter()
            .map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => self.protocol.doc.model.feed_column_chord_on(
                    *key,
                    *modifiers,
                    canvas_node.as_ref(),
                ),
                _ => false,
            })
            .collect();
        if taken.contains(&true) {
            // Focused-Spine `s` outside the Graph canvas opens `CanvasHolds::Step`.
            if let Some(step) = self
                .protocol
                .doc
                .model
                .picked_step()
                .cloned()
                .filter(|s| before_step.as_ref() != Some(s))
            {
                if self.deselect_panel_tile_cleanly() {
                    self.graph_reached_from = None;
                    self.canvas_holds = super::CanvasHolds::Step { step };
                } else {
                    self.protocol.doc.model.restore_pick(before_pick);
                }
            }
            let mut at = 0;
            ctx.input_mut(|i| {
                i.events.retain(|_| {
                    let keep = !taken.get(at).copied().unwrap_or(false);
                    at += 1;
                    keep
                });
            });
            ctx.request_repaint();
        }
    }

    /// **Keep a column put on a channel from the Outline**, by `z` and the
    /// channel or by the palette, on the hero, as the
    /// band's list keeps one: [`ChartDoc::keep_shelf_column_layer`] on the hero's
    /// plot, which draws it, joins its edits to the edits Save writes and marks
    /// the window unsaved. One route for the list's keep and this one, so the
    /// two leave the same spec for the same column. The Outline's columns are the
    /// held table's, so the column goes on the layer the shelf is on where that
    /// has them ([`Self::holds_held_columns`]), and on the first layer that does
    /// otherwise. A chart with no such layer refuses the column and says why
    /// (`a_column_from_the_outline_goes_only_on_a_layer_that_reads_its_table`).
    ///
    /// Only while the hero is drawn with its band, which is the dashboard on
    /// the canvas: a column put while the graph holds it is dropped, because a
    /// chart edit nobody can see, and that `u` there would not take back, is
    /// not one the window makes.
    pub(super) fn outline_put(&mut self, graph_on_canvas: bool) {
        let Some((channel, column)) = self.protocol.doc.model.take_column_put() else {
            return;
        };
        if graph_on_canvas || self.charts.shelf.drawn.is_none() {
            return;
        }
        let layers = hero_shelf_layers(&self.charts.doc);
        let reads_held = |layer: &ShelfLayer| self.holds_held_columns(layer.table.as_deref());
        let active = self.charts.shelf.active_layer;
        let layer = if layers.get(active).is_some_and(reads_held) {
            active
        } else if let Some(first) = layers.iter().position(reads_held) {
            first
        } else if layers.is_empty() || self.held_label().is_none() {
            // The edit itself says why such a plot takes none.
            0
        } else {
            self.charts.doc.refuse_column_of_no_layer(&column);
            return;
        };
        let table: &[brightfield_engine::ColumnProfile] =
            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        self.charts
            .doc
            .keep_shelf_column_layer(HERO_PLOT, layer, channel, &column, table);
    }

    /// The band under the hero's header, as the last frame drew it. `None` on a
    /// frame whose canvas drew no band: a document with no live spec, a window
    /// whose shelf is switched off, or a canvas that is not the dashboard.
    #[must_use]
    pub fn shelf_drawn(&self) -> Option<&BandDrawn> {
        self.charts.shelf.drawn.as_ref()
    }

    /// The shelf's layer strip as the last frame drew it, when drawn.
    #[must_use]
    pub fn shelf_layer_strip_drawn(&self) -> Option<&LayerStripDrawn> {
        self.charts.shelf.layer_strip.as_ref()
    }

    /// The editable layers on the hero plot, as `(table, mark_kind)` pairs.
    #[must_use]
    pub fn shelf_layers(&self) -> Vec<(Option<String>, String)> {
        hero_shelf_layers(&self.charts.doc)
            .into_iter()
            .map(|l| (l.table, l.kind.wire_name().to_string()))
            .collect()
    }

    /// The active layer index currently selected on the shelf.
    #[must_use]
    pub const fn shelf_active_layer(&self) -> usize {
        self.charts.shelf.active_layer
    }

    /// Switch the shelf to edit `layer` (clamped to the hero plot's layers),
    /// dropping any standing preview and closing an open column list.
    pub fn select_shelf_layer(&mut self, layer: usize) {
        let layers = hero_shelf_layers(&self.charts.doc);
        if layers.is_empty() {
            self.charts.shelf.active_layer = 0;
            return;
        }
        let target = layer.min(layers.len() - 1);
        if self.charts.shelf.active_layer != target {
            self.charts.shelf.active_layer = target;
            self.charts.doc.drop_shelf_preview();
            if let Some(band) = self.charts.shelf.band.as_mut() {
                band.leave();
            }
            self.protocol.doc.model.close_column_list();
            self.rebind_shelf();
        }
    }

    /// Give the shelf band the keys, as a click on one of its cells does.
    pub(super) fn shelf_take_keys(&mut self) {
        self.ws_mut().set_focus(PaneKey::new(CHART));
        self.charts.shelf.holds = true;
    }

    /// Open the shelf's Add layer table picker modal when `+ Add layer` is
    /// available. The tables the chart reads are listed first, so the sheet
    /// opens with its cursor on one, and a line over the chart's own bars is one
    /// key away.
    pub fn open_add_layer_sheet(&mut self, ctx: &egui::Context) -> bool {
        if !self.can_add_layer() {
            return false;
        }
        let model = &self.protocol.doc.model;
        let held_table = model.table();
        let mut choices = Vec::new();
        let (on_chart, others): (Vec<_>, Vec<_>) = model
            .tables()
            .into_iter()
            .map(|(id, label, _)| {
                let on_chart = self.name_on_chart(&label).is_some();
                (id, label, on_chart)
            })
            .partition(|(_, _, on_chart)| *on_chart);
        for (id, label, on_chart) in on_chart.into_iter().chain(others) {
            let is_held = held_table == Some(&id);
            let mut parts = Vec::new();
            if on_chart {
                parts.push("on this chart".to_string());
            }
            if let Some(rows) = model.node_row_count(&id) {
                parts.push(format!("{} rows", crate::column_header::thousands(rows)));
            } else if !is_held && !on_chart && !model.node_has_run(&id) {
                parts.push("not run yet".to_string());
            }
            choices.push(AddLayerChoice {
                id,
                label,
                detail: parts.join(" \u{b7} "),
            });
        }
        if choices.is_empty() {
            return false;
        }
        self.shelf_release();
        self.overlay = Some(super::Overlay::AddLayer(AddLayerSheet {
            choices,
            selected: 0,
            rows: Vec::new(),
        }));
        ctx.request_repaint();
        true
    }

    /// The table labels offered in the Add layer sheet while it is open.
    #[must_use]
    pub fn add_layer_choices(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(super::Overlay::AddLayer(sheet)) => Some(
                sheet
                    .choices
                    .iter()
                    .map(|c| {
                        if c.detail.is_empty() {
                            c.label.clone()
                        } else {
                            format!("{} \u{b7} {}", c.label, c.detail)
                        }
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Draw the Add layer table picker modal. Returns `(closes, chosen_table)`.
    pub(super) fn add_layer_ui(
        &self,
        ctx: &egui::Context,
        sheet: &mut AddLayerSheet,
    ) -> (bool, Option<AssetId>) {
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let (down, up) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::J),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::K),
            )
        });
        let last = sheet.choices.len().saturating_sub(1);
        if down {
            sheet.selected = (sheet.selected + 1).min(last);
        }
        if up {
            sheet.selected = sheet.selected.saturating_sub(1);
        }
        let chrome = ModalChrome::new()
            .title("Add layer")
            .enter_hint("add")
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-add-layer", &chrome, |ui| {
            add_layer_body(ui, sheet)
        });
        if enter || shown.inner {
            let chosen = sheet.choices.get(sheet.selected).map(|c| c.id.clone());
            (true, chosen)
        } else {
            (shown.dismissed, None)
        }
    }

    /// **Add a mark layer reading `table` to the hero plot on the canvas.**
    ///
    /// A table the chart reads already is read again under the same name, with
    /// nothing loaded. Another table's rows come from the held table, the
    /// Protocol's opening source, or the Protocol's last run
    /// (`rows_of_other_tables`), and its columns are profiled. Appends the mark
    /// layer, selects it on the shelf, and returns whether the layer was added.
    pub fn add_layer_from_table(&mut self, ctx: &egui::Context, table: &AssetId) -> bool {
        if !self.can_add_layer() {
            return false;
        }
        let model = &self.protocol.doc.model;
        let Some(label) = model
            .tabular_label_of(table)
            .or_else(|| model.label_of(table))
            .map(str::to_owned)
        else {
            return false;
        };
        if let Some(name) = self.name_on_chart(&label) {
            let profiles = if model.table() == Some(table) {
                node_move::held_profiles(self.moved.as_ref(), model).to_vec()
            } else {
                self.charts
                    .doc
                    .layer_table_profiles(&name)
                    .map(<[_]>::to_vec)
                    .unwrap_or_default()
            };
            return self.put_layer(ctx, &name, &label, None, &profiles);
        }
        let resolved: Result<(std::path::PathBuf, Vec<brightfield_engine::ColumnProfile>), String> =
            if model.table() == Some(table) {
                self.held_rows()
                    .ok_or_else(|| format!("the rows of {label} are not held"))
            } else if self.moved.is_some()
                && model
                    .source()
                    .is_some_and(|s| s.name.eq_ignore_ascii_case(&label))
            {
                let source = model.source().expect("checked above");
                let file =
                    std::path::absolute(&source.data).unwrap_or_else(|_| source.data.clone());
                Ok((file, source.profiles.clone()))
            } else {
                let dir = model
                    .source()
                    .map(|s| s.dir.clone())
                    .or_else(|| model.manifest_dir().map(std::path::Path::to_path_buf));
                match dir {
                    Some(dir) => {
                        match self.rows_of_other_tables(&dir, std::slice::from_ref(&label)) {
                            Ok(rows) => match rows.into_iter().next() {
                                Some((_, path)) => profile_layer_file(&label, &path)
                                    .map(|profiles| (path, profiles)),
                                None => Err(format!("run the Protocol first to create {label}")),
                            },
                            Err(e)
                                if label.eq_ignore_ascii_case(crate::boundaries::COUNTRIES)
                                    && crate::boundaries::has_bundled_countries(&dir) =>
                            {
                                match crate::boundaries::bundled_backdrop_copy() {
                                    Some(path) => profile_layer_file(&label, &path)
                                        .map(|profiles| (path, profiles)),
                                    None => Err(e),
                                }
                            }
                            Err(e) => Err(e),
                        }
                    }
                    None => Err("the Protocol has no folder to read tables from".to_string()),
                }
            };
        let (data_path, profiles) = match resolved {
            Ok(pair) => pair,
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Info,
                    format!("Could not add layer from {label}: {why}"),
                ));
                ctx.request_repaint();
                return false;
            }
        };
        self.put_layer(ctx, &label, &label, Some(&data_path), &profiles)
    }

    /// Append a layer over the table the page names `name` and the window
    /// `label` ([`ChartDoc::add_shelf_layer`]), and select it on the shelf.
    fn put_layer(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        label: &str,
        data_path: Option<&std::path::Path>,
        profiles: &[brightfield_engine::ColumnProfile],
    ) -> bool {
        match self
            .charts
            .doc
            .add_shelf_layer(HERO_PLOT, name, label, data_path, profiles)
        {
            Ok(new_layer) => {
                self.charts.shelf.active_layer = new_layer;
                if let Some(band) = self.charts.shelf.band.as_mut() {
                    band.leave();
                }
                self.protocol.doc.model.close_column_list();
                self.rebind_shelf();
                ctx.request_repaint();
                true
            }
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("Could not add layer from {label}: {why}"),
                ));
                ctx.request_repaint();
                false
            }
        }
    }

    /// **Remove `layer` from the hero plot on the canvas** when more than one
    /// editable layer exists. Returns whether the layer was removed.
    pub fn remove_shelf_layer(&mut self, ctx: &egui::Context, layer: usize) -> bool {
        let label = hero_shelf_layers(&self.charts.doc)
            .into_iter()
            .nth(layer)
            .and_then(|l| l.table)
            .map(|table| match self.held_label() {
                Some(held) if names_held_table(&table, held) => held.to_string(),
                _ => table,
            })
            .unwrap_or_else(|| format!("layer {}", layer + 1));
        if !self.charts.doc.remove_shelf_layer(HERO_PLOT, layer, &label) {
            return false;
        }
        let remaining = hero_shelf_layers(&self.charts.doc).len();
        self.charts.shelf.active_layer = self
            .charts
            .shelf
            .active_layer
            .min(remaining.saturating_sub(1));
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.leave();
        }
        self.protocol.doc.model.close_column_list();
        self.rebind_shelf();
        ctx.request_repaint();
        true
    }

    /// The shelf band's state, once a frame has drawn it.
    #[must_use]
    pub fn shelf_band(&self) -> Option<&ShelfBand> {
        self.charts.shelf.band.as_ref()
    }

    /// Whether the band has the keys, as `e` gives them and `Esc` takes them
    /// back.
    #[must_use]
    pub fn shelf_holds_keys(&self) -> bool {
        self.charts.shelf.holds
    }

    /// Whether the shelf's column list takes the typing: its query, or a typed
    /// row's field, while the shelf holds the keys. Neither is an egui text
    /// field.
    pub(super) fn shelf_takes_typing(&self) -> bool {
        self.charts.shelf.holds
            && self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing)
    }

    /// Draw the shelf band under the hero's header, or draw none.
    ///
    /// The band is authoring chrome: a picture of the dashboard that derives
    /// from the spec alone, as `brightfield-shot` makes it, draws none, and the
    /// capture path switches it off. It is on in a live window.
    pub fn set_shelf_band_drawn(&mut self, drawn: bool) {
        self.charts.shelf.enabled = drawn;
        if !drawn {
            self.shelf_release();
            self.charts.shelf.drawn = None;
            self.charts.shelf.layer_strip = None;
        }
    }
}

/// Whether `table` names the countries join step (`<held>_countries` or
/// `opened_countries`), which carries the held table's columns alongside
/// boundary columns added by the join.
fn is_countries_join_table(table: Option<&str>, held_label: Option<&str>) -> bool {
    let joined = |held: &str| {
        table.is_some_and(|t| t.eq_ignore_ascii_case(&crate::boundaries::join_step(held)))
    };
    joined(crate::data_file::SOURCE) || held_label.is_some_and(joined)
}

/// Build the shared [`crate::column_mark::ColumnMarkIndex`] for a shelf layer's
/// band and column picker: held layers receive full document facts, countries
/// join layers enrich matching held columns without injecting absent columns or
/// altering join-added columns, and unrelated tables resolve from their own
/// profiles.
fn layer_column_marks(
    profiles: &[brightfield_engine::ColumnProfile],
    is_held_layer: bool,
    is_countries_join: bool,
    facts: &crate::column_header::ColumnBandFacts,
    catalogue: Option<&brightfield_engine::semantic::SchemaCatalogue>,
) -> crate::column_mark::ColumnMarkIndex {
    let expanded = brightfield_engine::ColumnProfile::expand_struct_fields(profiles);
    let profiles = expanded.as_slice();
    if is_held_layer {
        crate::column_mark::ColumnMarkIndex::from_profiles(profiles, Some(facts), catalogue)
    } else if is_countries_join {
        crate::column_mark::ColumnMarkIndex::from_profiles_matching_facts(
            profiles, facts, catalogue,
        )
    } else {
        crate::column_mark::ColumnMarkIndex::from_profiles(profiles, None, catalogue)
    }
}

/// Draw the Add layer modal body: instructions, a bounded scrollable list of
/// Protocol tables, and the confirm button. Double-clicking a row or clicking
/// Add layer confirms immediately.
fn add_layer_body(ui: &mut egui::Ui, sheet: &mut AddLayerSheet) -> bool {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        egui::RichText::new("Pick a table from this Protocol to layer marks onto this chart.")
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    sheet.rows.clear();
    let mut confirmed = false;
    egui::ScrollArea::vertical()
        .id_salt("bf-add-layer-tables")
        .max_height(260.0)
        .show(ui, |ui| {
            for (at, choice) in sheet.choices.iter().enumerate() {
                let text = if choice.detail.is_empty() {
                    choice.label.clone()
                } else {
                    format!("{} \u{b7} {}", choice.label, choice.detail)
                };
                let row = chrome::selectable_row(ui, sheet.selected == at, &text);
                sheet.rows.push(row.rect);
                if row.clicked() {
                    sheet.selected = at;
                }
                if row.double_clicked() {
                    sheet.selected = at;
                    confirmed = true;
                }
            }
        });
    ui.add_space(gap);
    if ui.button("Add layer").clicked() {
        confirmed = true;
    }
    confirmed
}

#[cfg(test)]
mod tests {
    use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};
    use meridian_design::semantic::ColumnKind;

    use super::*;
    use crate::column_header::ColumnBandFacts;
    use crate::one_step::facts_of_column;

    fn stub_profile(name: &str, ty: &str, semantic: SemanticType) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: ty.to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 4,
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

    /// The columns `axis_columns` reads off a mark whose x is `x`.
    fn columns_on_x(x: &str) -> Vec<String> {
        let text = format!(
            "plot:\n  - mark: barY\n    data: {{ from: t }}\n    x: {x}\n    y: {{ count: }}\n"
        );
        let spec = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .expect("the chart parses")
            .spec;
        let plot = brightfield_spec::edit::plot_at_path(&spec, "root").expect("a plot");
        let mark = crate::shelf_edit::marks_of(plot)[0];
        let Some(super::ValueOrParamRef::Value(value)) = mark.options.get("x") else {
            panic!("no x in {text}");
        };
        let mut on = std::collections::BTreeSet::new();
        super::axis_columns(value, &|_| None, &mut on);
        on.into_iter().collect()
    }

    #[test]
    fn an_axis_puts_the_column_its_transform_is_of_on_the_chart() {
        for (x, column) in [
            ("Sold", "sold"),
            ("{ dateMonth: sold }", "sold"),
            ("{ bin: sold, interval: month }", "sold"),
            ("{ median: price }", "price"),
            ("{ sql: '\"price\" / 1e3' }", "price"),
            ("{ sum: price, orderby: sold }", "price"),
            ("{ quantile: [price, 0.9] }", "price"),
            ("{ sql: 'price / $scale' }", "price"),
        ] {
            assert_eq!(columns_on_x(x), [column], "{x}");
        }
        for x in [
            "{ sql: 'price / beds' }",
            "{ covariance: [price, beds] }",
            "{ argmax: [price, beds] }",
        ] {
            let on = columns_on_x(x);
            assert!(
                !on.iter().any(|c| c == "price" || c == "beds"),
                "{x} pictures neither column: {on:?}"
            );
        }
    }

    #[test]
    fn countries_join_layer_marks_preserve_held_finetype_labels_and_isolate_join_columns() {
        assert!(is_countries_join_table(
            Some("sales_countries"),
            Some("sales")
        ));
        assert!(is_countries_join_table(
            Some("opened_countries"),
            Some("sales")
        ));
        assert!(!is_countries_join_table(Some("benchmarks"), Some("sales")));

        let facts = ColumnBandFacts::new(&[
            facts_of_column(&stub_profile(
                "country",
                "VARCHAR",
                SemanticType::Labelled {
                    label: "geography.location.country".to_owned(),
                    confidence: 0.99,
                    check: ValueCheck::NoConstraint,
                },
            )),
            facts_of_column(&stub_profile(
                "recorded_on",
                "VARCHAR",
                SemanticType::Labelled {
                    label: "datetime.date.iso".to_owned(),
                    confidence: 0.99,
                    check: ValueCheck::NoConstraint,
                },
            )),
            facts_of_column(&stub_profile(
                "held_only_dropped",
                "DOUBLE",
                SemanticType::Unlabelled,
            )),
        ]);

        // Unlabelled live-session profiles for `<held>_countries` (no FineType labels)
        // plus a join-added `geom` and `iso_a3` column.
        let join_profiles = vec![
            stub_profile("country", "VARCHAR", SemanticType::NotAsked),
            stub_profile("recorded_on", "VARCHAR", SemanticType::NotAsked),
            stub_profile("iso_a3", "VARCHAR", SemanticType::NotAsked),
            stub_profile("geom", "GEOMETRY", SemanticType::NotAsked),
        ];

        let join_marks = layer_column_marks(&join_profiles, false, true, &facts, None);
        assert_eq!(
            join_marks.get("country").expect("country").kind,
            Some(ColumnKind::Place),
            "held country column on countries join keeps Place kind"
        );
        assert_eq!(
            join_marks.get("country").expect("country").glyph.name(),
            "map-pin"
        );
        assert_eq!(
            join_marks.get("recorded_on").expect("recorded_on").kind,
            Some(ColumnKind::DateTime),
            "held date VARCHAR column on countries join keeps DateTime kind"
        );
        assert_eq!(
            join_marks.get("iso_a3").expect("iso_a3").kind,
            Some(ColumnKind::Words),
            "join-added VARCHAR column resolves from storage without borrowing held facts"
        );
        assert_eq!(
            join_marks.get("geom").expect("geom").kind,
            None,
            "join-added unlabelled GEOMETRY column resolves from storage as neutral"
        );
        assert!(
            join_marks.get("held_only_dropped").is_none(),
            "held columns absent from join profiles are not injected"
        );

        // Unrelated table with a same-named `country` column must not borrow held facts.
        let other_marks = layer_column_marks(&join_profiles, false, false, &facts, None);
        assert_eq!(
            other_marks.get("country").expect("country").kind,
            Some(ColumnKind::Words)
        );
        assert_eq!(
            other_marks.get("recorded_on").expect("recorded_on").kind,
            Some(ColumnKind::Words)
        );
    }
}
