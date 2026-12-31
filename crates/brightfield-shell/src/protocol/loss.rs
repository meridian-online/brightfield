//! What each step of the Protocol lost ([`crate::step_loss`]), read off the
//! graph, the run's record and what the window has read of the steps.

use std::collections::BTreeSet;

use brightfield_protocol::graph::{AssetId, AssetKind};

use crate::step_loss::{Held, Loss, StepKind, StepLoss, StepReadings, ValueCount};

use super::ProtocolModel;

impl ProtocolModel {
    /// What the window has read of this Protocol's steps.
    #[must_use]
    pub fn step_readings(&self) -> &StepReadings {
        &self.step_readings
    }

    /// Take what the window has read of this Protocol's steps, for its rows and
    /// the Step section to say.
    pub fn set_step_readings(&mut self, readings: &StepReadings) {
        self.step_readings.clone_from(readings);
    }

    /// The SQL steps of the Protocol, with their text.
    pub(crate) fn sql_steps(&self) -> impl Iterator<Item = (&str, &str)> {
        self.sql_sources.iter().map(|(step, sql)| {
            let sql = self.step_files.get(step).unwrap_or(sql);
            (step.as_str(), sql.as_str())
        })
    }

    /// The table of `step` whose companion `__failed` table holds the values
    /// that did not convert as it was typed: the table and the companion.
    fn typed_source_of(&self, step: &str) -> Option<(&AssetId, &AssetId)> {
        let nodes = &self.graph_full.nodes;
        let (table, node) = nodes.iter().find(|(_, node)| {
            node.step.as_deref() == Some(step)
                && node.kind.is_tabular()
                && node.kind != AssetKind::Source
                && !node.label.ends_with("__failed")
        })?;
        let wanted = format!("{}__failed", node.label);
        let failed = nodes.iter().find(|(_, failed)| {
            failed.kind.is_tabular() && failed.label.eq_ignore_ascii_case(&wanted)
        })?;
        Some((table, failed.0))
    }

    /// The companion table of the values that did not convert, when `step`
    /// types a source as it loads.
    #[must_use]
    pub fn not_converted_table(&self, step: &str) -> Option<&AssetId> {
        self.typed_source_of(step).map(|(_, failed)| failed)
    }

    /// The table `step` makes, when it makes one.
    #[must_use]
    pub fn table_made_by(&self, step: &str) -> Option<&AssetId> {
        let mut made = self.graph_full.nodes.iter().filter(|(_, node)| {
            node.step.as_deref() == Some(step)
                && node.kind.is_tabular()
                && node.kind != AssetKind::Source
        });
        let first = made.next().map(|(id, _)| id);
        first.filter(|_| made.next().is_none())
    }

    /// Each table a step makes, with its label.
    pub(crate) fn step_tables(&self) -> impl Iterator<Item = (&AssetId, &str)> {
        self.graph_full
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.step.is_some() && node.kind.is_tabular() && node.kind != AssetKind::Source
            })
            .map(|(id, node)| (id, node.label.as_str()))
    }

    /// Whether the counts the run recorded are still those of `step` as it
    /// stands: the run made its table, and neither it nor anything above it has
    /// changed since.
    #[must_use]
    pub fn step_counts_stand(&self, step: &str) -> bool {
        !self.is_typed(step) && self.step_ran(step) && self.step_stale_state(step).is_none()
    }

    /// Whether a step after `step` changes `table`. The run counts each table's
    /// rows as it ends, so its count of `table` is then not of the rows `step`
    /// read or made. The run's record is asked as well as the steps as they
    /// are now, since a step may have been edited after it.
    fn changed_after(&self, step: &str, table: &AssetId) -> bool {
        let label = self.graph_full.nodes.get(table).map(|node| &node.label);
        let ran_at = self.steps.get(step).map(|ran| ran.place);
        let changed_in_the_run = self.steps.values().any(|later| {
            ran_at.is_some_and(|at| later.place > at)
                && (later.writes.iter())
                    .any(|name| label.is_some_and(|label| label.eq_ignore_ascii_case(name)))
        });
        if changed_in_the_run {
            return true;
        }
        let seams = &self.graph_full.seams;
        let Some(at) = seams.get(step).map(|seam| seam.index) else {
            return false;
        };
        let is_later = |via: Option<&str>| {
            let via = via.and_then(|via| seams.get(via));
            via.is_some_and(|later| later.index > at)
        };
        // A step that makes the table again from no other has no edge to it.
        let made_by = self.graph_full.nodes.get(table);
        is_later(made_by.and_then(|node| node.step.as_deref()))
            || (self.graph_full.edges.iter())
                .any(|edge| edge.to == *table && is_later(edge.via.as_deref()))
    }

    /// Whether the run's `table` no longer holds the rows `step` read from it:
    /// a later step changes it, or `step` writes over it, or it is a view of a
    /// table that has gone the same way.
    fn replaced_since(&self, step: &str, table: &AssetId) -> bool {
        let mut look = vec![table];
        let mut seen: BTreeSet<&AssetId> = BTreeSet::new();
        while let Some(table) = look.pop() {
            if !seen.insert(table) {
                continue;
            }
            if self.table_made_by(step) == Some(table) || self.changed_after(step, table) {
                return true;
            }
            let node = self.graph_full.nodes.get(table);
            let is_view = node.is_some_and(|node| {
                let label = node.label.to_lowercase();
                let name = label.strip_prefix("main.").unwrap_or(&label);
                self.step_readings.views.contains(name)
            });
            if is_view {
                let under = self.graph_full.edges.iter();
                look.extend(under.filter(|e| e.to == *table).map(|e| &e.from));
            }
        }
        false
    }

    /// Whether a later step changes the table `step` makes.
    pub(crate) fn output_changed_later(&self, step: &str) -> bool {
        let made = self.table_made_by(step);
        made.is_some_and(|made| self.changed_after(step, made))
    }

    /// Whether a table `step` reads no longer holds the rows it read, so no
    /// query over the run's tables can say what `step` lost.
    pub(crate) fn input_is_gone(&self, step: &str) -> bool {
        let mut edges = self.graph_full.edges.iter();
        edges.any(|edge| edge.via.as_deref() == Some(step) && self.replaced_since(step, &edge.from))
    }

    /// What a query over the run's tables counted `step` as having lost, as
    /// `loss` says it, or why there is no count.
    fn counted_loss(&self, step: &str, loss: impl Fn(u64) -> Loss) -> Loss {
        match self.step_readings.counts.get(step) {
            Some(ValueCount::Counted(n)) => loss(*n),
            Some(ValueCount::Failed(why)) => Loss::Uncounted(why.clone()),
            None => {
                let held = self.step_readings.held.clone();
                held.map_or(Loss::NotCounted, Loss::Held)
            }
        }
    }

    /// The tables `step` reads, with the rows the run counted in each. One
    /// written over since is left out, as the count is not of what `step` read.
    fn rows_read_by(&self, step: &str) -> Vec<(String, u64)> {
        let mut read: Vec<(String, u64)> = Vec::new();
        for edge in &self.graph_full.edges {
            if edge.via.as_deref() != Some(step) || self.replaced_since(step, &edge.from) {
                continue;
            }
            let Some(node) = self.graph_full.nodes.get(&edge.from) else {
                continue;
            };
            let Some(rows) = self
                .node_row_count(&edge.from)
                .filter(|_| node.kind.is_tabular())
            else {
                continue;
            };
            if !read.iter().any(|(label, _)| *label == node.label) {
                read.push((node.label.clone(), rows));
            }
        }
        read
    }

    /// **What `step` lost in the last run**, or `None` for a step that makes no
    /// one table, or that no file records yet.
    #[must_use]
    pub fn step_loss(&self, step: &str) -> Option<StepLoss> {
        if self.is_typed(step) {
            return None;
        }
        let made = self.table_made_by(step)?;
        let kind = self.step_readings.kinds.get(step);
        let typed_source = self.typed_source_of(step);
        let says_what_came_in = typed_source.is_some()
            || !matches!(kind, None | Some(StepKind::Other | StepKind::TypeChange));
        let filters = matches!(kind, Some(StepKind::Filter { .. }));
        if !self.step_counts_stand(step) {
            return Some(StepLoss {
                rows_in: Vec::new(),
                rows_out: None,
                loss: Loss::None,
                filters,
                can_show: false,
                needs_run: true,
            });
        }
        // The run's count of a table a later step changes is of what that left.
        let changed_later = self.output_changed_later(step);
        let mut rows_out = self.node_row_count(made).filter(|_| !changed_later);
        let mut rows_in = if says_what_came_in {
            self.rows_read_by(step)
        } else {
            Vec::new()
        };
        let loss = if let Some((_, failed)) = typed_source {
            self.node_row_count(failed)
                .map_or(Loss::None, Loss::ValuesNotConverted)
        } else {
            match kind {
                Some(StepKind::Filter { table, .. }) => {
                    rows_in.retain(|(label, _)| label.eq_ignore_ascii_case(table));
                    if self.input_is_gone(step) {
                        Loss::None
                    } else if changed_later {
                        let lost = if self.rows_left_out_sql(step).is_some() {
                            self.counted_loss(step, Loss::RowsLeftOut)
                        } else {
                            Loss::None
                        };
                        if let (Some((_, came)), Loss::RowsLeftOut(n)) = (rows_in.first(), &lost) {
                            rows_out = came.checked_sub(*n);
                        }
                        lost
                    } else {
                        match (rows_in.first(), rows_out) {
                            (Some((_, came)), Some(kept)) => {
                                came.checked_sub(kept).map_or(Loss::None, Loss::RowsLeftOut)
                            }
                            _ => Loss::None,
                        }
                    }
                }
                Some(StepKind::Layout(_)) if self.input_is_gone(step) => Loss::None,
                Some(StepKind::Layout(_)) => self.counted_loss(step, Loss::ValuesNotConverted),
                _ => Loss::None,
            }
        };
        Some(StepLoss {
            rows_in,
            rows_out,
            loss,
            filters,
            can_show: !filters || self.rows_left_out_sql(step).is_some(),
            needs_run: false,
        })
    }

    /// The query of the rows `step`, a filter, left out, where its condition
    /// would say the same of each row again.
    pub(crate) fn rows_left_out_sql(&self, step: &str) -> Option<&str> {
        match self.step_readings.kinds.get(step)? {
            StepKind::Filter { left_out, .. } => left_out.as_deref(),
            _ => None,
        }
    }

    /// Whether `step` is of a kind that can leave rows out or fail to convert
    /// values, so its section says to run it while it has no counts.
    #[must_use]
    pub fn may_lose(&self, step: &str) -> bool {
        self.typed_source_of(step).is_some()
            || matches!(
                self.step_readings.kinds.get(step),
                Some(StepKind::Filter { .. } | StepKind::Layout(_))
            )
    }

    /// The words `step`'s row says after its row count, when it lost something.
    pub(super) fn loss_words(&self, step: &str) -> Option<String> {
        self.step_loss(step)?.loss.row_words()
    }

    /// What the steps a closed drawer holds lost, in the words its row says.
    /// Values a source typed as it loaded could not convert are left to the
    /// row's badge, which counts them.
    pub(super) fn losses_together(&self, steps: &[String]) -> Option<String> {
        let losses: Vec<Loss> = steps
            .iter()
            .filter(|step| self.typed_source_of(step).is_none())
            .filter_map(|step| Some(self.step_loss(step)?.loss))
            .collect();
        crate::step_loss::together(&losses)
    }

    /// Why no query is started over this Protocol's tables, while none is.
    #[must_use]
    pub fn queries_held(&self) -> Option<&Held> {
        self.step_readings.held.as_ref()
    }
}

/// What the Step section offers beside what a step lost.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LossOffer {
    /// The rows or values the grid shows in place of a table's, while it does.
    pub showing: Option<Showing>,
    /// Whether they are still being read.
    pub reading: bool,
    /// Whether the grid shows the repair's preview, which it is kept from.
    pub repair_shown: bool,
    /// Why the last ones asked for could not be read.
    pub refused: Option<String>,
    /// A change of a column's type that reads values the step could not.
    pub repair: Option<Repair>,
    /// Why the repair cannot be kept, when it cannot.
    pub repair_refused: Option<String>,
}

/// What the grid shows of a step's losses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// The rows it left out or the values it could not convert.
    Lost,
    /// Those values as the repair would read them.
    Repair,
}

/// A change of one column's type that reads values its step could not convert,
/// and leaves each value it reads now as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repair {
    /// The step it edits.
    pub step: String,
    /// The table the step types.
    pub dataset: String,
    /// The column.
    pub column: String,
    /// The type it would be read as.
    pub finetype: String,
    /// How the values are written, in words: `with a currency sign`.
    pub written: &'static str,
    /// How many values would convert.
    pub converts: u64,
}

/// What a reader asked of a step's losses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LossAsk {
    /// Show the rows left out, or the values not converted.
    Show(String),
    /// Put the step's own table back.
    Back,
    /// Preview the repair.
    PreviewRepair,
    /// Keep it.
    KeepRepair,
}

/// The heading of what a step lost in the Step section.
pub const LOSS_LABEL: &str = "In the last run";

/// The button that opens the rows a filter left out.
pub const SHOW_ROWS_LEFT_OUT: &str = "Show the rows left out";

/// The button that opens the values that did not convert.
pub const SHOW_VALUES_NOT_CONVERTED: &str = "Show the values not converted";

/// The button that puts the step's table back in the grid.
pub const BACK_TO_TABLE: &str = "Back to the step's table";

/// The button that keeps the repair the grid previews.
pub const KEEP_REPAIR: &str = "Keep this change";

/// What the Step section says of a step whose counts are not those of a run.
pub const LOSS_NEEDS_RUN: &str = "Run the Protocol to see what this step leaves out. It has not \
     run, or it or a step before it has changed since.";

/// What the Step section says in place of [`SHOW_ROWS_LEFT_OUT`] where asking a
/// filter's condition again may leave out other rows.
pub const LOST_ROWS_MAY_DIFFER: &str = "They cannot be shown. This step's condition may \
     leave out other rows when it is asked again, as one that uses the time or chance does.";

/// The button that previews `repair`.
#[must_use]
pub fn repair_label(repair: &Repair) -> String {
    format!("Preview reading them in {}", repair.column)
}

/// **What a step lost**, in the Step section: what came in, what went out and
/// what was lost, with the way to those rows or values, and a repair where one
/// is known. Nothing for a step that says nothing of its rows.
pub(super) fn loss_ui(
    ui: &mut egui::Ui,
    step: &str,
    loss: &StepLoss,
    may_lose: bool,
    offer: &LossOffer,
    held: Option<&Held>,
    mode: crate::design::Mode,
) -> Option<LossAsk> {
    use crate::column_header::thousands;
    use crate::step_loss::{rows_left_out, values_not_converted, NOT_COUNTED_YET};
    use brightfield_workbench::chrome;
    use meridian_design::spacing;

    if loss.needs_run && !may_lose {
        return None;
    }
    if !loss.needs_run && loss.rows_out.is_none() && loss.loss == Loss::None {
        return None;
    }
    let sem = meridian_design::semantic(mode.is_dark());
    let line = |ui: &mut egui::Ui, text: &str, ink| {
        ui.label(
            egui::RichText::new(text)
                .font(super::ui_font())
                .color(chrome::colour(ink)),
        );
    };
    ui.add_space(spacing::SPACE_4);
    line(ui, &LOSS_LABEL.to_uppercase(), sem.text.muted);
    if loss.needs_run {
        line(ui, LOSS_NEEDS_RUN, sem.text.muted);
        return None;
    }
    let rows = |n: u64| {
        let noun = if n == 1 { "row" } else { "rows" };
        format!("{} {noun}", thousands(n))
    };
    for (table, came) in &loss.rows_in {
        line(
            ui,
            &format!("{} in from {table}", rows(*came)),
            sem.text.primary,
        );
    }
    if let Some(made) = loss.rows_out {
        line(ui, &format!("{} out", rows(made)), sem.text.primary);
    }
    let show =
        match &loss.loss {
            Loss::None => None,
            Loss::RowsLeftOut(n) => {
                line(ui, &rows_left_out(*n), sem.text.primary);
                (*n > 0).then_some(SHOW_ROWS_LEFT_OUT)
            }
            Loss::ValuesNotConverted(n) => {
                line(ui, &values_not_converted(*n), sem.text.primary);
                (*n > 0).then_some(SHOW_VALUES_NOT_CONVERTED)
            }
            Loss::NotCounted => {
                let said = format!(
                    "{}: {NOT_COUNTED_YET}.",
                    if loss.filters {
                        "Rows left out"
                    } else {
                        "Values not converted"
                    }
                );
                line(ui, &said, sem.text.muted);
                None
            }
            Loss::Uncounted(why) => {
                let said =
                    format!(
                "The {} could not be counted: {why} They are counted again after the next run.",
                if loss.filters { "rows left out" } else { "values that did not convert" }
            );
                line(ui, &said, sem.text.muted);
                None
            }
            Loss::Held(held) => {
                line(ui, &held.said, sem.text.muted);
                None
            }
        };
    let show = show?;
    if !loss.can_show {
        line(ui, LOST_ROWS_MAY_DIFFER, sem.text.muted);
        return None;
    }
    if let Some(held) = held {
        line(ui, &held.said, sem.text.muted);
        return None;
    }
    let mut asked = None;
    ui.add_space(spacing::SPACE_2);
    if offer.showing.is_some() {
        if ui.button(BACK_TO_TABLE).clicked() {
            asked = Some(LossAsk::Back);
        }
    } else if ui.button(show).clicked() {
        asked = Some(LossAsk::Show(step.to_string()));
    }
    if offer.reading {
        line(ui, "Reading them\u{2026}", sem.text.muted);
    }
    if let Some(why) = &offer.refused {
        line(
            ui,
            &format!("They could not be read: {why}"),
            sem.text.muted,
        );
    }
    if let Some(repair) = offer.repair.as_ref().filter(|r| r.step == step) {
        ui.add_space(spacing::SPACE_4);
        line(
            ui,
            &format!(
                "{} of the values in {} {} written {}. This step can read them as numbers.",
                thousands(repair.converts),
                repair.column,
                if repair.converts == 1 { "is" } else { "are" },
                repair.written
            ),
            sem.text.primary,
        );
        if offer.showing == Some(Showing::Repair) {
            let keep = ui.add_enabled(
                offer.repair_shown && offer.repair_refused.is_none(),
                egui::Button::new(KEEP_REPAIR),
            );
            if keep.clicked() {
                asked = Some(LossAsk::KeepRepair);
            }
            if let Some(why) = &offer.repair_refused {
                line(ui, why, sem.text.muted);
            }
        } else if ui.button(repair_label(repair)).clicked() {
            asked = Some(LossAsk::PreviewRepair);
        }
    }
    asked
}

impl super::ProtocolDoc {
    /// Draw what `step` lost, and record what was asked of it.
    pub(super) fn draw_loss(&mut self, ui: &mut egui::Ui, step: &str, mode: crate::design::Mode) {
        // A picked step that failed says why, as its table does and the
        // console's Problems.
        if matches!(self.model.pick(), Some(super::Pick::Step(_))) {
            let problems = self.model.problems();
            if let Some(problem) = problems
                .iter()
                .find(|p| p.step == step && p.check.is_none())
            {
                super::inspector_pane::failure_ui(ui, &problem.message, mode);
            }
        }
        let Some(loss) = self.model.step_loss(step) else {
            return;
        };
        let may_lose = self.model.may_lose(step);
        let held = self.model.queries_held().cloned();
        let asked = loss_ui(
            ui,
            step,
            &loss,
            may_lose,
            &self.loss_offer,
            held.as_ref(),
            mode,
        );
        if let Some(asked) = asked {
            self.loss_ask = Some(asked);
            ui.ctx().request_repaint();
        }
    }
}
