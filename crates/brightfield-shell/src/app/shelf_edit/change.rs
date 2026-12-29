//! Previewing and keeping an outcome of the Inspector's Change section.
//!
//! A change the shelf already writes goes through the shelf's own preview and
//! keep, so its words, its undo and its place among the edits Save writes are
//! the shelf's. Edits no row writes go through the same page load here.

use brightfield_engine::ColumnProfile;
use brightfield_spec::ast::Spec;
use brightfield_workbench::channel::ShelfChannel;

use super::{ChartDoc, ChartFault, RowLayer, ShelfKeep, WaitingStepJob, SHELF_REFUSED};
use crate::outcomes::{apply_edits, Change};
use crate::shelf_edit::{
    put_colour_layer, put_column_layer, put_label_layer, put_mark_layer, put_size_layer,
    RuleWritten,
};
use brightfield_spec::layout::PlotAxis;

/// The name a preview of edits is held under in place of a column's: `name`
/// after a character no column list offers, so it is never read as a column.
fn held_as(name: &str) -> String {
    format!("{EDITS_MARK}{name}")
}

/// The character [`held_as`] puts first.
const EDITS_MARK: char = '\u{0}';

/// `held` as the shelf's cell reads it: a preview of edits is of no column, so
/// the cell keeps the name it has.
pub(super) fn previewed_column(held: &str) -> &str {
    if held.starts_with(EDITS_MARK) {
        ""
    } else {
        held
    }
}

impl ChartDoc {
    /// **Draw `change` as a preview**, on the chart as it is kept. `name` says
    /// which outcome it is, so one already drawn or loading is not asked for
    /// again. Nothing joins the edits Save writes. Returns whether the page
    /// drawn changed, or its load began.
    pub fn preview_change(
        &mut self,
        plot: usize,
        layer: usize,
        name: &str,
        change: &Change,
        table: &[ColumnProfile],
    ) -> bool {
        match change {
            Change::Row(edit) => self.preview_axis_row_layer(plot, layer, edit, table),
            Change::Mark(kind) => self.preview_shelf_mark_layer(plot, layer, *kind, table),
            Change::Column { channel, column } => {
                self.preview_shelf_column_layer(plot, layer, *channel, column, table)
            }
            Change::Edits(edits) => {
                let held = held_as(name);
                if self
                    .shelf_load
                    .as_ref()
                    .is_some_and(|l| l.layer == layer && l.column == held)
                {
                    return false;
                }
                self.settle_shelf_keep();
                self.return_to_now();
                if self
                    .shelf_preview
                    .as_ref()
                    .is_some_and(|p| p.layer == layer && p.column == held)
                {
                    self.cancel_shelf_load();
                    return false;
                }
                if self.refuse_edit_on_named_chart_plot(plot) {
                    self.drop_shelf_preview();
                    return false;
                }
                let Some((_, spec)) = self.shelf_kept_target(plot) else {
                    return false;
                };
                match apply_edits(&spec, edits) {
                    Ok(Some(edited)) => self.install_shelf_preview(
                        edited,
                        layer,
                        ShelfChannel::Mark,
                        held,
                        None,
                        edits.clone(),
                    ),
                    Ok(None) => self.drop_shelf_preview(),
                    Err(refusal) => {
                        self.drop_shelf_preview();
                        self.interaction_fault =
                            Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                        false
                    }
                }
            }
            Change::WithStep { step, edits } => {
                let held = held_as(name);
                if self
                    .shelf_load
                    .as_ref()
                    .is_some_and(|l| l.layer == layer && l.column == held)
                {
                    return false;
                }
                self.settle_shelf_keep();
                self.return_to_now();
                if self
                    .shelf_preview
                    .as_ref()
                    .is_some_and(|p| p.layer == layer && p.column == held)
                {
                    self.cancel_shelf_load();
                    return false;
                }
                if self.refuse_edit_on_named_chart_plot(plot) {
                    self.drop_shelf_preview();
                    return false;
                }
                let Some((_, spec)) = self.shelf_kept_target(plot) else {
                    return false;
                };
                let output_parquet = match self.next_waiting_step_parquet(&step.step_name) {
                    Ok(path) => path,
                    Err(why) => {
                        self.drop_shelf_preview();
                        self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, why));
                        return false;
                    }
                };
                let source_alias = (!spec.data.contains_key(&step.on)
                    && spec.data.contains_key(crate::data_file::SOURCE))
                .then(|| (crate::data_file::SOURCE.to_string(), step.on.clone()));
                self.install_shelf_preview_with_step(super::ShelfPreviewRequest {
                    spec,
                    layer,
                    channel: ShelfChannel::Mark,
                    column: held,
                    row: None,
                    edits: edits.clone(),
                    waiting_step: Some(WaitingStepJob {
                        step: step.clone(),
                        edits: edits.clone(),
                        output_parquet,
                        source_alias,
                    }),
                })
            }
        }
    }

    /// **Keep `change`**, drawn as [`Self::preview_change`] draws it: one move,
    /// which one Step back takes back. `label` is what the move is called where
    /// the shelf has no words of its own for it. Returns whether it was kept,
    /// or will be once its page lands.
    pub fn keep_change(
        &mut self,
        plot: usize,
        layer: usize,
        name: &str,
        label: &str,
        change: &Change,
        table: &[ColumnProfile],
    ) -> bool {
        match change {
            Change::Row(edit) => self.set_axis_row_layer(plot, layer, edit, table),
            Change::Mark(kind) => self.keep_shelf_mark_layer(plot, layer, *kind, table),
            Change::Column { channel, column } => {
                self.keep_shelf_column_layer(plot, layer, *channel, column, table)
            }
            Change::Edits(_) | Change::WithStep { .. } => {
                self.preview_change(plot, layer, name, change, table);
                let held = held_as(name);
                if let Some(load) = self
                    .shelf_load
                    .as_mut()
                    .filter(|l| l.layer == layer && l.column == held)
                {
                    load.keep = Some(ShelfKeep::Edits {
                        words: label.to_string(),
                    });
                    return true;
                }
                match self.shelf_preview.take() {
                    Some(preview) if preview.layer == layer && preview.column == held => {
                        self.keep_preview_as(preview, label.to_string());
                        true
                    }
                    other => {
                        self.shelf_preview = other;
                        false
                    }
                }
            }
        }
    }

    /// Write on the keep still loading, if one is, the choice that asked for
    /// it, so the same choice made again while it loads is known for a repeat.
    pub(crate) fn name_shelf_keep(&mut self, name: &str, layer: usize) {
        if let Some(load) = self.shelf_load.as_mut().filter(|l| l.keep.is_some()) {
            load.named = Some((name.to_string(), layer));
        }
    }

    /// Whether the keep still loading was asked for by the choice `name` on
    /// `layer`.
    pub(crate) fn shelf_keep_is(&self, name: &str, layer: usize) -> bool {
        self.shelf_load
            .as_ref()
            .and_then(|l| l.named.as_ref())
            .is_some_and(|(held, on)| held == name && *on == layer)
    }

    /// The edits Save would write, in the order they were kept.
    #[cfg(test)]
    pub(crate) fn pending_edits(&self) -> &[brightfield_spec::edit::ChartEdit] {
        &self.pending_edits
    }

    /// The spec `change` makes of the chart as it is kept, for a small picture
    /// of it, made without loading a page. `None` where the edit is refused or
    /// leaves the chart as it is.
    #[must_use]
    pub fn changed_spec(
        &self,
        plot: usize,
        layer: usize,
        change: &Change,
        table: &[ColumnProfile],
    ) -> Option<Spec> {
        let (path, mut spec) = self.shelf_kept_target(plot)?;
        let edits = match change {
            Change::Row(edit) => {
                let named = self
                    .shelf_kept_page()
                    .is_some_and(|(live, _)| live.names_charts());
                let rule = self.row_rule_written(plot, &spec, &path, edit);
                let on = RowLayer {
                    index: layer,
                    table,
                };
                return Self::axis_row_written(&spec, &path, on, edit, named, &rule)
                    .ok()
                    .flatten()
                    .map(|(spec, _)| spec);
            }
            Change::Edits(edits) => return apply_edits(&spec, edits).ok().flatten(),
            Change::WithStep { edits, .. } => return apply_edits(&spec, edits).ok().flatten(),
            Change::Mark(kind) => put_mark_layer(&mut spec, &path, layer, *kind, table),
            Change::Column { channel, column } => {
                let axis = match channel {
                    ShelfChannel::X => PlotAxis::X,
                    ShelfChannel::Y => PlotAxis::Y,
                    ShelfChannel::Colour => {
                        return put_colour_layer(&mut spec, &path, layer, column, table)
                            .is_ok_and(|edits| !edits.is_empty())
                            .then_some(spec)
                    }
                    ShelfChannel::Label => {
                        return put_label_layer(&mut spec, &path, layer, column, table)
                            .is_ok_and(|edits| !edits.is_empty())
                            .then_some(spec)
                    }
                    ShelfChannel::Size => {
                        return put_size_layer(&mut spec, &path, layer, column, table)
                            .is_ok_and(|edits| !edits.is_empty())
                            .then_some(spec)
                    }
                    ShelfChannel::Mark => return None,
                };
                let old = if layer == 0 {
                    self.rule_written(plot, &spec, &path, axis, table)
                } else {
                    RuleWritten::default()
                };
                put_column_layer(&mut spec, &path, layer, axis, column, table, &old)
            }
        };
        edits.is_ok_and(|edits| !edits.is_empty()).then_some(spec)
    }
}
