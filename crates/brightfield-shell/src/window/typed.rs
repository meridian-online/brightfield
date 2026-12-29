//! Statements typed on the chart palette's statement form: what a statement
//! is read against and what the form says of it, its rows in the grid, keeping
//! a statement or an operation's draft as a step of the Protocol, and the row
//! counts of the kept steps.

use std::collections::BTreeSet;

use brightfield_workbench::PaneKey;
use meridian_design::spacing;
use meridian_egui::{Notification, NotificationId, Severity};

use crate::data_grid::DATA;
use crate::protocol::NodeView;
use crate::typed_card::TypedSaid;
use crate::typed_sql::{
    spawn_row_count_behind, typed_step_name, PartView, RowCount, TypedAnswer, TypedReads,
    TypedSource, TypedStep,
};

use super::{named_list, Ask, CanvasHolds, MeridianApp, Overlay};

/// A count of a kept statement's rows under way on a worker: the step it
/// counts, the chain it counts through, and where the count arrives.
pub(super) struct TypedCount {
    name: String,
    chain: Vec<(String, brightfield_engine::PreviewOp)>,
    pub(super) answer: RowCount,
}

/// Whether the statement `answer` answered reads the table `name`.
fn reads_table(answer: &TypedAnswer, name: &str) -> bool {
    answer
        .reading
        .tables
        .iter()
        .any(|table| table.eq_ignore_ascii_case(name))
}

/// The banner's title when a statement that reads a step removed and not yet saved is kept.
pub const NOT_KEPT_READS_REMOVED: &str = "This statement was not kept";

/// The sentence a statement not kept says when it reads what the removed steps `removed` make.
pub(super) fn reads_removed_sentence(removed: &[String]) -> String {
    let (makes, is, them) = if removed.len() == 1 {
        ("makes", "is", "it")
    } else {
        ("make", "are", "them")
    };
    format!(
        "It reads what {} {makes}, which {is} removed. Put {them} back first.",
        named_list(removed)
    )
}

/// The banner that says a statement typed over a join's rows was not kept, and why.
const NOT_KEPT_ON_A_JOIN_BANNER: &str = "not-kept-on-a-join";

/// What it says.
pub const NOT_KEPT_ON_A_JOIN_BODY: &str =
    "A step on a join cannot be kept yet. Keep it on one of the join's tables instead.";

/// Optional extra metadata attached when keeping an operation draft.
#[derive(Default)]
pub(crate) struct DraftExtras {
    pub(crate) extensions: Vec<String>,
    pub(crate) patch: Option<crate::typed_sql::PatchStep>,
    pub(crate) join_config: Option<crate::typed_sql::KeptJoinStep>,
    /// Where the step writes, with the saved credential set picked for it
    /// ([`TypedStep::destination`]).
    pub(crate) destination: Option<crate::destination_picker::ChosenDestination>,
}

impl MeridianApp {
    /// The kept statement whose table's grid the canvas holds, when it holds
    /// one.
    pub(super) fn typed_step_in_front(&self) -> Option<&TypedStep> {
        if !self.has_protocol_to_save() {
            return None;
        }
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = self.canvas_holds()
        else {
            return None;
        };
        let model = &self.protocol.doc.model;
        self.charts
            .doc
            .typed_steps()
            .iter()
            .find(|step| model.node_of_step_table(&step.name) == Some(node))
    }

    /// The kept **statement** whose table's grid the canvas holds: the step a statement typed on
    /// the form corrects in place. A step an operation made is not one. Its text is arc's model,
    /// so a statement typed over its grid is a step of its own
    /// (`the_statement_form_over_a_drafts_grid_starts_empty`).
    pub(super) fn statement_in_front(&self) -> Option<&TypedStep> {
        self.typed_step_in_front()
            .filter(|step| step.operation.is_none())
    }

    /// **Build or drop the statement's reads to match the overlay slot**: a
    /// reader for the statement form when it has just opened, and none once
    /// the slot holds anything else, which stops any read under way and gives
    /// the grid back.
    pub(super) fn typed_follows_the_overlay(&mut self, ctx: &egui::Context) {
        let Some(Overlay::Statement(card)) = self.overlay.as_ref() else {
            self.typed = None;
            self.typed_where_in_grid = None;
            self.charts.doc.clear_typed_where();
            return;
        };
        if self.typed.is_some() {
            return;
        }
        let Some(source) = self.typed_source(card.replacing()) else {
            return;
        };
        let wake = ctx.clone();
        let mut typed = TypedReads::new(source, self.typed_pause, move || wake.request_repaint())
            .with_hooks(self.charts.doc.preview_hooks().clone());
        typed.warm_up();
        let now = std::time::Instant::now();
        typed.edit(card.text(), now);
        if let Some(left) = typed.pause_left(now) {
            ctx.request_repaint_after(left);
        }
        self.typed = Some(Box::new(typed));
    }

    /// Extension preview policy for the open Protocol: manifest pins (when
    /// present), trust state (`self.restricted.is_none() && self.held_untrusted().is_none()`),
    /// active edition, and the shared install coordinator.
    pub(super) fn preview_extension_config(
        &self,
        pins: Option<&crate::extensions_ensure::ExtensionPins>,
    ) -> crate::extensions_ensure::PreviewExtensionConfig {
        crate::extensions_ensure::PreviewExtensionConfig {
            pins: pins.cloned().unwrap_or_default(),
            protocol_trusted: self.restricted.is_none() && self.held_untrusted().is_none(),
            edition: crate::edition::current(),
            coordinator: crate::extensions_ensure::shared_coordinator(),
        }
    }

    /// What a statement on the statement form is read against: the window's
    /// data file and the table it loads as, with the steps the Protocol
    /// generated after the load as the steps the statement may read; each
    /// read runs only those the statement reads and theirs. Over the kept
    /// statement `replacing`, the statements kept after it are left out: they
    /// may read it, so it cannot read them.
    pub(super) fn typed_source(&self, replacing: Option<&str>) -> Option<TypedSource> {
        let model = &self.protocol.doc.model;
        let source = model.source()?;
        let reader = brightfield_engine::FileReader::for_path(&source.data)?;
        let generated = model.generated();
        let mut steps = generated.map(|g| g.steps.clone()).unwrap_or_default();
        if let Some(replacing) = replacing {
            let later: BTreeSet<&str> = self
                .charts
                .doc
                .typed_steps()
                .iter()
                .skip_while(|step| step.name != replacing)
                .skip(1)
                .map(|step| step.name.as_str())
                .collect();
            steps.retain(|step| !later.contains(step.name.as_str()));
        }
        let load_extensions = generated
            .map(|g| g.load_extensions.clone())
            .unwrap_or_default();
        let extensions = self.preview_extension_config(generated.map(|g| &g.extension_pins));
        Some(TypedSource {
            data: source.data.clone(),
            reader,
            root_table: source.name.clone(),
            steps,
            order: self.charts.doc.grid_view().order.clone(),
            runner: self.runner.clone(),
            shown: self.charts.doc.column_facts().shown().clone(),
            casts: source.casts.clone(),
            // A table of the model is made by no step of the chain: a read that names one
            // loads it from its grid copy, where the folder holds one written since the
            // Protocol's database last changed. The spine writes the copy of each table an
            // operation takes.
            file_roots: {
                let mut roots = self.current_model_file_roots();
                for (table, path) in self.current_operator_table_file_roots() {
                    if !roots.iter().any(|(t, _)| t.eq_ignore_ascii_case(&table)) {
                        roots.push((table, path));
                    }
                }
                roots
            },
            load_extensions,
            extensions,
        })
    }

    /// **Where the statement form stands**: where the palette stood as it
    /// opened, as wide as the palette and with its top where the palette's
    /// top was, reaching down to `SPACE_4` above the foot of the window's
    /// content as the statement grows. Typing SQL turns the palette into the
    /// form in place, so the card the eye is on does not move. A form opened
    /// straight onto a kept statement, with no palette drawn in this window
    /// yet, has no palette's place to take: it stands centred across the
    /// content, at the palette's default width, a third of the way down. That
    /// is near where the palette opens, not exactly there, since the
    /// palette's height is not known until it has drawn.
    pub(super) fn typed_card_place(&self, ctx: &egui::Context) -> egui::Rect {
        use meridian_egui::MeridianUi as _;
        let content = ctx.content_rect();
        let gutter = spacing::SPACE_4;
        let at = self.palette_place.unwrap_or_else(|| {
            let width = ctx.tokens().modal_width_default;
            egui::Rect::from_min_size(
                egui::pos2(
                    content.center().x - width / 2.0,
                    content.top() + content.height() / 3.0,
                ),
                egui::vec2(width, 0.0),
            )
        });
        // Kept within the content, should the window have shrunk since the
        // palette drew.
        let width = at.width().min(content.width() - 2.0 * gutter).max(0.0);
        let left = at.left().clamp(
            content.left() + gutter,
            (content.right() - gutter - width).max(content.left() + gutter),
        );
        let bottom = content.bottom() - gutter;
        let top = at
            .top()
            .clamp(content.top() + gutter, bottom.max(content.top() + gutter));
        egui::Rect::from_min_max(
            egui::pos2(left, top),
            egui::pos2(left + width, bottom.max(top)),
        )
    }

    /// What the row under the statement says now: DuckDB's reason when the
    /// text as it stands was refused; otherwise, once it has been read, the
    /// filter it would be when arc reads it as a filter of the loaded table,
    /// the held step it would take the place of, and a step of its own when
    /// neither. Nothing while it is being read. A refusal waits until the text
    /// has rested for [`crate::typed_sql::REFUSAL_PAUSE`], unless Cmd+Enter
    /// asked for the read (`a_refusal_is_said_once_the_text_rests_or_the_author_asks`
    /// in `tests/typed_sql_reads.rs`).
    /// `replacing` is the held step the form opened over, when there is one;
    /// the form is out of the overlay slot while it is drawn, so it is handed
    /// in.
    pub(super) fn typed_said_now(&self, replacing: Option<&str>) -> Option<TypedSaid> {
        use crate::operation::Recognised;
        let typed = self.typed.as_ref()?;
        if let Some(reason) = typed.refusal() {
            let left = typed.refusal_left(std::time::Instant::now());
            return left
                .is_none_or(|left| left.is_zero())
                .then(|| TypedSaid::Refused(reason.to_owned()));
        }
        let answer = typed.current()?;
        Some(match &answer.recognised {
            Recognised::FilterRows { .. } if self.typed_where(answer).is_some() => {
                TypedSaid::Filter {
                    table: self.protocol.doc.model.source()?.name.clone(),
                    rows: answer.filter_rows,
                    refused: answer.filter_refused.clone(),
                }
            }
            _ => {
                let name = self.kept_name(answer, replacing);
                if replacing == Some(name.as_str()) {
                    TypedSaid::Replaces(name)
                } else {
                    TypedSaid::SqlStep
                }
            }
        })
    }

    /// **The condition a statement lands in `where` as**, when arc read
    /// `answer` as a filter of the loaded table and the field can take it
    /// ([`crate::app::ChartDoc::where_takes`]): the canvas shows the loaded table's rows,
    /// not a step's grid or another node's.
    pub(super) fn typed_where<'a>(&self, answer: &'a TypedAnswer) -> Option<&'a str> {
        use crate::operation::Recognised;
        let Recognised::FilterRows { on, condition } = &answer.recognised else {
            return None;
        };
        let model = &self.protocol.doc.model;
        let on_table = match self.canvas_holds() {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => model.table() == Some(node),
            _ => true,
        };
        let table = model
            .table_label()
            .or_else(|| model.source().map(|s| s.name.as_str()))?;
        (on_table && self.charts.doc.where_takes(on, table)).then_some(condition.as_str())
    }

    /// **Hand the grid the rows of the statement on the form**, when a read of
    /// it has found some, and name the step it would be kept as. `None` while
    /// the form is shut or before a read of it has found rows, when the grid
    /// shows what it would anyway, and when the rows are a filter the `where`
    /// field can take, which the loaded table's grid previews instead
    /// ([`crate::app::ChartDoc::preview_typed_where`]), unless the part at the
    /// caret cannot be read on its own: the whole statement's rows are then
    /// shown here, under the line saying why. The rows of the part at the
    /// caret are shown in place of any of these ([`Self::typed_part_in_grid`]).
    pub(super) fn typed_grid_step(&mut self) -> Option<String> {
        // An operation being made shows its rows the same way, and no statement form stands
        // while one is made.
        if let Some(step) = self.making_grid_step() {
            return Some(step);
        }
        let Some(Overlay::Statement(_)) = &self.overlay else {
            return None;
        };
        if let Some(step) = self.typed_part_in_grid() {
            return Some(step);
        }
        let answer = self.typed.as_ref()?.shown()?;
        // A part at the caret that cannot be read on its own is said over the
        // whole statement's rows, which a filter's own grid has no line for.
        let part_refused = matches!(
            self.typed.as_deref().and_then(TypedReads::part_view),
            Some(PartView::Refused(..))
        );
        let faded = self.typed.as_ref()?.faded();
        // A filter the `where` field can take is previewed on the loaded
        // table's own grid, with the page and count the read found.
        if let Some(condition) = self.typed_where(answer).filter(|_| !part_refused) {
            if self.typed_where_in_grid.as_deref() != Some(answer.text.as_str()) {
                let (text, condition, rows, profile) = (
                    answer.text.clone(),
                    condition.to_owned(),
                    answer.filter_rows,
                    answer.profile.clone(),
                );
                match answer.filter_page.clone() {
                    Some(page) => {
                        self.charts
                            .doc
                            .preview_typed_where(&condition, page, rows, &profile);
                        self.typed_where_in_grid = Some(text);
                        self.typed_profile_in_grid = Some(profile);
                    }
                    None => {
                        self.charts.doc.clear_typed_where();
                        self.typed_where_in_grid = None;
                        // A filter whose page was refused previews no rows,
                        // so no band is drawn from its profile.
                        if let Some(typed) = self.typed.as_mut() {
                            typed.stop_unwanted_profile();
                        }
                    }
                }
            } else if !self
                .typed_profile_in_grid
                .as_ref()
                .is_some_and(|p| p.same(&answer.profile))
            {
                // The rows' profile landed after them: the band takes it, and
                // the cursor and a field being edited stay where they are.
                let profile = answer.profile.clone();
                self.charts.doc.set_typed_where_statistics(&profile);
                self.typed_profile_in_grid = Some(profile);
            }
            self.charts.doc.set_typed_faded(faded);
            return None;
        }
        self.typed_where_in_grid = None;
        self.charts.doc.clear_typed_where();
        // These rows draw a band, so a profile stopped while nothing drew one
        // is read again.
        if answer.profile == crate::typed_sql::TypedProfile::Stopped {
            if let Some(typed) = self.typed.as_mut() {
                typed.profile_if_stopped();
            }
        }
        let Some(Overlay::Statement(card)) = &self.overlay else {
            return None;
        };
        let typed = self.typed.as_ref()?;
        let answer = typed.shown()?;
        let step = self.kept_name(answer, card.replacing());
        // A part at the caret that cannot be read on its own says why above
        // the whole statement's rows.
        let refused_line = match typed.part_view() {
            Some(PartView::Refused(part, why)) => Some(part.refused_line(why)),
            _ => None,
        };
        let shown_as = match &refused_line {
            Some(line) => format!("{}\u{0}{line}", answer.text),
            None => answer.text.clone(),
        };
        if self.typed_in_grid.as_deref() != Some(shown_as.as_str())
            || self.charts.doc.grid_preview().is_none()
        {
            self.typed_in_grid = Some(shown_as);
            let profile = answer.profile.clone();
            let statistics =
                crate::data_grid::PreviewStatistics::of(&profile, &self.charts.doc.column_facts());
            let mut preview =
                crate::data_grid::GridPreview::of_typed(step.clone(), answer.page.clone())
                    .with_statistics(statistics);
            if let Some(line) = refused_line {
                preview = preview.with_part_line(line);
            }
            self.charts.doc.show_typed_preview(preview);
            self.typed_profile_in_grid = Some(profile);
        } else if !self
            .typed_profile_in_grid
            .as_ref()
            .is_some_and(|p| p.same(&answer.profile))
        {
            // The rows' profile landed after them: the band takes it, and the
            // cursor stays where it is.
            let profile = answer.profile.clone();
            self.charts.doc.set_typed_preview_statistics(&profile);
            self.typed_profile_in_grid = Some(profile);
        }
        self.charts.doc.set_typed_faded(faded);
        Some(step)
    }

    /// **Hand the grid the rows of the part of the statement the caret is
    /// in**, under the line naming that part, and name the step the statement
    /// would be kept as, or the part when the statement has not been read.
    /// `None` while the caret is in no part, before a part's rows are read,
    /// and when the part at the caret cannot be read on its own, when the
    /// grid shows the whole statement; but while the whole statement does not
    /// read either, that part's own last rows stay. While the caret is in a part of a
    /// filter the `where` field can take, the part's rows are shown in place
    /// of the filter's.
    fn typed_part_in_grid(&mut self) -> Option<String> {
        let Some(Overlay::Statement(card)) = &self.overlay else {
            return None;
        };
        let typed = self.typed.as_ref()?;
        let Some(PartView::Rows(part)) = typed.part_view() else {
            return None;
        };
        let step = match typed.shown().filter(|answer| answer.text == part.text) {
            Some(answer) => self.kept_name(answer, card.replacing()),
            None => part.part.called(),
        };
        // The step and the line are in the key, so a name that changes
        // with the rows unchanged (the statement's answer landing after the
        // part's, or a second part with the same query) is drawn.
        let line = part.part.line();
        let shown_as = format!(
            "part\u{0}{}\u{0}{}\u{0}{step}\u{0}{line}",
            part.text, part.part.sql
        );
        let profile = part.profile.clone();
        self.typed_where_in_grid = None;
        self.charts.doc.clear_typed_where();
        if self.typed_in_grid.as_deref() != Some(shown_as.as_str())
            || self.charts.doc.grid_preview().is_none()
        {
            let statistics =
                crate::data_grid::PreviewStatistics::of(&profile, &self.charts.doc.column_facts());
            let preview = crate::data_grid::GridPreview::of_typed(step.clone(), part.page.clone())
                .with_statistics(statistics)
                .with_part_line(line)
                .of_a_part();
            self.charts.doc.show_typed_preview(preview);
            self.typed_in_grid = Some(shown_as);
            self.typed_profile_in_grid = Some(profile);
        } else if !self
            .typed_profile_in_grid
            .as_ref()
            .is_some_and(|p| p.same(&profile))
        {
            // The part's profile landed after its rows: the band takes it, and
            // the cursor stays where it is.
            self.charts.doc.set_typed_preview_statistics(&profile);
            self.typed_profile_in_grid = Some(profile);
        }
        let faded = self.typed.as_deref().is_some_and(TypedReads::part_faded);
        self.charts.doc.set_typed_faded(faded);
        Some(step)
    }

    /// The name a statement answered by `answer` is kept as: the name of the
    /// kept statement it takes the place of, `replacing`, while that is still
    /// kept and unless it reads that statement's own table, which makes it a
    /// step after it; otherwise a
    /// name of its own ([`typed_step_name`]) that no step of the Protocol has.
    fn kept_name(&self, answer: &TypedAnswer, replacing: Option<&str>) -> String {
        // A held step Save or Run recorded while the form stood is no longer
        // kept, and recorded SQL is not edited, so the correction takes a
        // name of its own
        // (`a_correction_of_a_step_saved_meanwhile_is_kept_as_a_new_step` in
        // `tests/typed_sql_keep.rs`).
        let still_kept = |name: &&str| {
            self.charts
                .doc
                .typed_steps()
                .iter()
                .any(|step| step.name == *name)
        };
        if let Some(name) = replacing
            .filter(still_kept)
            .filter(|name| !reads_table(answer, name))
        {
            return name.to_owned();
        }
        let model = &self.protocol.doc.model;
        let mut taken: BTreeSet<String> = model
            .generated()
            .map(|g| g.steps.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        taken.extend(model.source().map(|s| s.name.clone()));
        taken.extend(self.charts.doc.typed_steps().iter().map(|s| s.name.clone()));
        typed_step_name(&answer.reading, &taken)
    }

    /// **Keep the statement `answer` answered as a step**: in place of the
    /// kept statement `replacing` under its name, unless it reads that
    /// statement's table, and otherwise at the foot of the Protocol. The
    /// Protocol is laid out again with it, its table is brought to the front
    /// in the grid with the cursor on its first cell and the keys, and its
    /// rows are counted on a worker.
    ///
    /// When `views_are_steps` is false, nothing is kept and a banner says so
    /// (`a_statement_typed_on_a_joins_grid_is_kept_and_recorded`).
    pub(super) fn keep_statement(
        &mut self,
        ctx: &egui::Context,
        answer: &TypedAnswer,
        replacing: Option<&str>,
    ) {
        // Over a join's rows a statement has no table of the Protocol's to be a step on, so it
        // is refused rather than held as work no Save could record.
        if !self.charts.doc.views_are_steps() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(NOT_KEPT_ON_A_JOIN_BANNER),
                    Severity::Warning,
                    "Could not keep this step on a join",
                )
                .body(NOT_KEPT_ON_A_JOIN_BODY),
            );
            ctx.request_repaint();
            return;
        }
        // A statement that reads what a step removed and not yet saved makes would read a table
        // the Save takes out, so it is refused, naming the step.
        let reads_removed: Vec<String> = {
            let model = &self.protocol.doc.model;
            let read: Vec<String> = answer
                .reading
                .tables
                .iter()
                .map(|t| t.to_lowercase())
                .collect();
            self.charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|step| model.tables_of_step(step).iter().any(|t| read.contains(t)))
                .collect()
        };
        if !reads_removed.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    NOT_KEPT_READS_REMOVED,
                )
                .body(reads_removed_sentence(&reads_removed)),
            );
            ctx.request_repaint();
            return;
        }
        let name = self.kept_name(answer, replacing);
        let reads = answer.reading.tables.clone();
        if replacing == Some(name.as_str()) {
            self.charts
                .doc
                .replace_typed(&name, answer.text.clone(), reads);
        } else {
            self.charts.doc.keep_typed(TypedStep {
                name: name.clone(),
                statement: answer.text.clone(),
                reads,
                rows: None,
                operation: None,
                check: None,
                patch: None,
                operator: None,
                join_config: None,
                command: None,
                extensions: Vec::new(),
                destination: None,
            });
        }
        self.operation
            .invalidate_kept_schemas_for(&name, self.charts.doc.typed_steps());
        self.operation
            .record_kept_output_schema(&name, &answer.page);
        self.bring_kept_to_front(ctx, &name);
    }

    /// **Keep an operation's draft as the step `name`**: `request` is what arc
    /// is asked to record at the next Save, and `model` the SQL arc writes for
    /// it, which the step's grid previews by running. A step already kept
    /// under `name` is corrected in place; otherwise the step goes at the foot
    /// of the Protocol. The Protocol is laid out again with it and its table is
    /// brought to the front in the grid, as a kept statement's is. No file is
    /// written.
    ///
    /// Whether the step was kept. Over a join's rows no step is kept, as for a statement;
    /// nor under a name the Protocol holds, nor one that reads what a removed step makes.
    /// Each of those raises a banner saying so.
    pub fn keep_draft(
        &mut self,
        ctx: &egui::Context,
        name: String,
        request: crate::operation::StepRequest,
        model: String,
    ) -> bool {
        self.keep_draft_with_extras(ctx, name, request, model, DraftExtras::default())
    }

    /// [`Self::keep_draft`], carrying declared extensions, optional grid-edited
    /// `patch-rows` metadata, or cleaned-join commit metadata.
    pub(crate) fn keep_draft_with_extras(
        &mut self,
        ctx: &egui::Context,
        name: String,
        request: crate::operation::StepRequest,
        model: String,
        extras: DraftExtras,
    ) -> bool {
        let DraftExtras {
            extensions,
            patch,
            join_config,
            destination,
        } = extras;
        if !self.charts.doc.views_are_steps() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(NOT_KEPT_ON_A_JOIN_BANNER),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(NOT_KEPT_ON_A_JOIN_BODY),
            );
            ctx.request_repaint();
            return false;
        }
        let kept = self
            .charts
            .doc
            .typed_steps()
            .iter()
            .any(|step| step.name == name);
        // A name a recorded step or the loaded table holds would lay out two steps of one name,
        // and arc would refuse the second at Save. The caller names a draft free of them; this
        // holds it to that.
        let taken = {
            let model = &self.protocol.doc.model;
            let lower = name.to_lowercase();
            !kept
                && (model
                    .source()
                    .is_some_and(|source| source.name.to_lowercase() == lower)
                    || model
                        .generated()
                        .is_some_and(|g| g.steps.iter().any(|s| s.name.to_lowercase() == lower)))
        };
        if taken {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(format!("The Protocol already has a table named {name}.")),
            );
            ctx.request_repaint();
            return false;
        }
        // A step that reads what a step removed and not yet saved makes would read a table the
        // Save takes out, so it is refused, naming the step, as a statement is.
        let reads_removed: Vec<String> = {
            let model = &self.protocol.doc.model;
            let read: Vec<String> = crate::typed_sql::tables_read(&request)
                .iter()
                .map(|t| t.to_lowercase())
                .collect();
            self.charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|step| model.tables_of_step(step).iter().any(|t| read.contains(t)))
                .collect()
        };
        if !reads_removed.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(reads_removed_sentence(&reads_removed)),
            );
            ctx.request_repaint();
            return false;
        }
        if kept {
            self.charts
                .doc
                .replace_draft(&name, request, model, extensions, patch, join_config);
            self.charts.doc.set_kept_destination(&name, destination);
            self.operation
                .invalidate_kept_schemas_for(&name, self.charts.doc.typed_steps());
        } else {
            self.charts.doc.keep_typed(TypedStep {
                name: name.clone(),
                statement: model,
                reads: crate::typed_sql::tables_read(&request),
                rows: None,
                operation: Some(request),
                check: None,
                patch,
                operator: None,
                join_config,
                command: None,
                extensions,
                destination,
            });
        }
        self.bring_kept_to_front(ctx, &name);
        true
    }

    /// **Keep an `op:` operator step as the unsaved step `name`**: overlays
    /// its typed `reads`/`produces` assets on the Protocol graph and spine
    /// (without writing `arcform.yaml` or executing the operator) so Save
    /// (`⌘S`) or Run records it through `arc operator record`.
    ///
    /// Replaces an existing unsaved operator step of the same `name` in place.
    /// Returns `false` (leaving state untouched) on an untrusted, read-only,
    /// or non-editable Protocol, on a name collision with an existing step, or
    /// when a table the operator reads is marked for removal.
    pub fn keep_operator_step(
        &mut self,
        name: String,
        operator: crate::typed_sql::OperatorStep,
        ctx: &egui::Context,
    ) -> bool {
        if self.editable_protocol_dir().is_none() {
            return false;
        }
        let lower = name.to_lowercase();
        let replacing_kept = self
            .charts
            .doc
            .typed_steps()
            .iter()
            .any(|s| s.name == name && s.operator.is_some());
        let taken = !replacing_kept && {
            let model = &self.protocol.doc.model;
            self.charts
                .doc
                .typed_steps()
                .iter()
                .any(|s| s.name.to_lowercase() == lower)
                || model
                    .source()
                    .is_some_and(|source| source.name.to_lowercase() == lower)
                || model
                    .generated()
                    .is_some_and(|g| g.steps.iter().any(|s| s.name.to_lowercase() == lower))
                || model.has_step(&name)
        };
        if taken {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(format!("The Protocol already has a step named {name}.")),
            );
            ctx.request_repaint();
            return false;
        }
        let reads_removed: Vec<String> = {
            let model = &self.protocol.doc.model;
            let read_tables: Vec<String> = operator
                .reads
                .iter()
                .filter(|a| a.kind.eq_ignore_ascii_case("table"))
                .map(|a| a.name.to_lowercase())
                .collect();
            self.charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|step| {
                    model
                        .tables_of_step(step)
                        .iter()
                        .any(|t| read_tables.contains(t))
                })
                .collect()
        };
        if !reads_removed.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(reads_removed_sentence(&reads_removed)),
            );
            ctx.request_repaint();
            return false;
        }
        if replacing_kept {
            if !self.charts.doc.replace_operator(&name, operator) {
                return false;
            }
        } else {
            let reads = operator.reads.iter().map(|a| a.name.clone()).collect();
            self.charts.doc.keep_typed(TypedStep {
                name: name.clone(),
                statement: String::new(),
                reads,
                rows: None,
                operation: None,
                check: None,
                patch: None,
                operator: Some(operator),
                join_config: None,
                command: None,
                extensions: Vec::new(),
                destination: None,
            });
        }
        self.lay_out_typed_steps();
        self.protocol.doc.model.select_step_output(&name);
        ctx.request_repaint();
        true
    }

    /// Lay the Protocol out again with the kept steps, bring the table of the
    /// kept step `name` to the front in the grid with the cursor on its first
    /// cell and the keys, and count its rows on a worker.
    fn bring_kept_to_front(&mut self, ctx: &egui::Context, name: &str) {
        self.typed_in_grid = None;
        self.lay_out_typed_steps();
        let model = &mut self.protocol.doc.model;
        model.select_step_table(name);
        if let Some(node) = model.node_of_step_table(name).cloned() {
            self.canvas_holds = CanvasHolds::View {
                node,
                view: NodeView::Grid,
            };
        }
        // The grid is handed the step's preview now, since a change of what
        // it shows lets go of the cursor, and the cursor is put on it after.
        let preview = self.preview_request();
        self.charts.doc.show_preview(preview, ctx);
        self.charts.doc.grid_cursor = Some(crate::data_grid::GridCursor { row: 0, col: 0 });
        self.charts.doc.grid_cursor_reveal = true;
        // The grid takes the keys, so the cursor moves and the band answers.
        self.ws_mut().set_focus(PaneKey::new(DATA));
        self.count_typed_rows(ctx, None);
        // Counted just now, so the next frame does not take the step as one
        // come back to.
        self.typed_front = Some(name.to_owned());
        ctx.request_repaint();
    }

    /// Lay the Protocol out again from the folder with the statements kept
    /// and not yet saved after its steps. A Protocol that grows out of its
    /// one step takes the rails a Protocol of several opens with, as a Save
    /// that adds a step does.
    pub(super) fn lay_out_typed_steps(&mut self) {
        self.operation
            .prune_kept_schemas(self.charts.doc.typed_steps());
        let was_one_step = self.ledger_opens_collapsed();
        self.step_sql_read = None;
        let reloaded = if let Some(source) = self.protocol.doc.model.source().cloned() {
            source.inputs_with_typed(self.charts.doc.typed_steps())
        } else if let Some(dir) = self.editable_protocol_dir() {
            let duckdb = crate::run::reading_duckdb();
            crate::protocol::load_protocol_through_arc_with_typed(
                &dir,
                duckdb.as_deref(),
                self.charts.doc.typed_steps(),
            )
        } else {
            return;
        };
        match reloaded {
            Ok(inputs) => {
                self.protocol.doc.open_for_reload(inputs, false);
                self.bump_step_values_revision();
                self.hold_moved_node(false);
                if was_one_step && !self.ledger_opens_collapsed() {
                    self.apply_rail_defaults_for_growth();
                }
                self.say_folder_refused();
                self.say_reading_refused();
                self.say_refused(Ask::Not);
                self.say_possible_copies();
                self.wire_chart_columns();
            }
            Err(e) => eprintln!("the Protocol could not be laid out with its typed steps: {e}"),
        }
    }

    /// **Count a kept step's rows again when its grid comes back to the
    /// front** and it still has no count: the last one was refused, which a
    /// file since put back or an extension since installed may have mended.
    /// Once each time it comes to the front, so a count that is refused again
    /// is not read on every frame.
    pub(super) fn recount_typed_step_in_front(&mut self, ctx: &egui::Context) {
        let front = self.typed_step_in_front();
        if front.map(|step| step.name.as_str()) == self.typed_front.as_deref() {
            return;
        }
        let front = front.map(|step| step.name.clone());
        if let Some(name) = &front {
            self.count_typed_rows(ctx, Some(name));
        }
        self.typed_front = front;
    }

    /// Start a count of the rows of each kept statement, or of `only` when it
    /// names one, not yet counted and not being counted through the chain it
    /// now reads.
    fn count_typed_rows(&mut self, ctx: &egui::Context, only: Option<&str>) {
        let model = &self.protocol.doc.model;
        let (Some(generated), Some(source)) = (model.generated(), model.source()) else {
            return;
        };
        let Some(reader) = brightfield_engine::FileReader::for_path(&source.data) else {
            return;
        };
        for step in self
            .charts
            .doc
            .typed_steps()
            .iter()
            .filter(|s| only.is_none_or(|name| s.name == name))
            .filter(|s| {
                s.rows.is_none() && s.check.is_none() && s.operator.is_none() && s.command.is_none()
            })
        {
            let Some(chain) = crate::generated::preview_chain(generated, &step.name) else {
                continue;
            };
            // A kept step may read a table of the model, which its chain loads.
            let chain = self.chain_over_model_tables(&source.name, &generated.steps, chain);
            if self
                .typed_counts
                .iter()
                .any(|c| c.name == step.name && c.chain == chain)
            {
                continue;
            }
            let wake = ctx.clone();
            let answer = spawn_row_count_behind(
                TypedSource {
                    data: source.data.clone(),
                    reader,
                    root_table: source.name.clone(),
                    steps: generated.steps.clone(),
                    order: None,
                    runner: self.runner.clone(),
                    shown: crate::data_grid::Shown::new(),
                    casts: source.casts.clone(),
                    // The chain handed over already loads the tables the spine picked.
                    file_roots: Vec::new(),
                    load_extensions: generated.load_extensions.clone(),
                    extensions: self.preview_extension_config(Some(&generated.extension_pins)),
                },
                chain.clone(),
                self.charts.doc.preview_hooks().beside_the_grid(),
                move || wake.request_repaint(),
            );
            self.typed_counts.push(TypedCount {
                name: step.name.clone(),
                chain,
                answer,
            });
        }
    }

    /// Land each count of a kept statement's rows that has arrived on the
    /// chart document and the Protocol, when the statement still reads
    /// through the chain it was counted through: one corrected since was
    /// counted again.
    pub(super) fn poll_typed_counts(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let mut landed = Vec::new();
        self.typed_counts
            .retain(|count| match count.answer.try_recv() {
                Ok(Ok(rows)) => {
                    landed.push((count.name.clone(), count.chain.clone(), rows));
                    false
                }
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => false,
                Err(TryRecvError::Empty) => true,
            });
        for (name, chain, rows) in landed {
            let current = self.protocol.doc.model.generated().and_then(|g| {
                crate::generated::preview_chain(g, &name)
                    .map(|chain| self.chain_over_model_tables(&g.root_table, &g.steps, chain))
            });
            if current.as_ref() == Some(&chain) {
                self.charts.doc.set_typed_rows(&name, rows);
                self.protocol.doc.model.set_typed_rows(&name, rows);
            }
        }
    }

    /// The statement on the statement form, while the chart palette is one —
    /// a test hook.
    #[must_use]
    pub fn typed_statement(&self) -> Option<&str> {
        match self.overlay.as_ref() {
            Some(Overlay::Statement(card)) => Some(card.text()),
            _ => None,
        }
    }

    /// What the row under the statement says, while the form is open — a test
    /// hook.
    #[must_use]
    pub fn typed_said(&self) -> Option<String> {
        let Some(Overlay::Statement(card)) = self.overlay.as_ref() else {
            return None;
        };
        self.typed_said_now(card.replacing())
            .map(|said| said.line())
    }

    /// Where the statement form was drawn on the last frame, while it is open
    /// — a test hook.
    #[must_use]
    pub fn typed_card_rect(&self) -> Option<egui::Rect> {
        match self.overlay.as_ref() {
            Some(Overlay::Statement(card)) => card.rect(),
            _ => None,
        }
    }

    /// The names listed at the statement form's caret on the last frame, each
    /// with where its row was drawn — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_names(&self) -> Vec<(String, egui::Rect)> {
        match self.overlay.as_ref() {
            Some(Overlay::Statement(card)) => card.names_listed(),
            _ => Vec::new(),
        }
    }

    /// The line above the grid naming the part of the statement its rows
    /// are, while the statement form shows a part's rows or says why it
    /// cannot — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_part_line(&self) -> Option<String> {
        self.charts
            .doc
            .grid_preview()
            .and_then(|p| p.part_line().map(str::to_owned))
    }

    /// The part of the statement the form's caret is in — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_part(&self) -> Option<crate::typed_sql::StatementPart> {
        self.typed.as_ref()?.part().cloned()
    }

    /// Whether the part of the statement at the caret is being read — a
    /// test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_part_pending(&self) -> bool {
        self.typed.as_deref().is_some_and(TypedReads::reading_part)
    }

    /// The statement form's text marked on the last frame, with the query
    /// washed and the expression boxed in it — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_marked(&self) -> Option<(String, crate::typed_sql::CaretFocus)> {
        match self.overlay.as_ref() {
            Some(Overlay::Statement(card)) => card.marked().cloned(),
            _ => None,
        }
    }

    /// Whether what those names are worked out from is being read — a test
    /// hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_names_pending(&self) -> bool {
        self.typed.as_deref().is_some_and(TypedReads::names_pending)
    }

    /// How many reads of the statement form's text were stopped because the
    /// text moved past them, while the form is open — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_reads_superseded(&self) -> Option<usize> {
        self.typed.as_deref().map(TypedReads::superseded)
    }

    /// Whether the rows of the statement on the form are being profiled for
    /// the grid's column band — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_profile_pending(&self) -> bool {
        self.typed.as_deref().is_some_and(TypedReads::profiling)
    }

    /// How many counts of kept statements' rows are under way — a test hook.
    #[doc(hidden)]
    #[must_use]
    pub fn typed_counts_pending(&self) -> usize {
        self.typed_counts.len()
    }

    /// Read a statement once it has rested for `pause` in place of
    /// [`crate::typed_sql::TYPED_PAUSE`], from the next statement form opened.
    #[doc(hidden)]
    pub fn set_typed_pause(&mut self, pause: std::time::Duration) {
        self.typed_pause = pause;
    }

    /// **Read the statement on the form now, and wait up to `patience` for
    /// its answer**: true once it has rows and their profile, or a refusal,
    /// for the text as it stands. A test's way past the pause and the worker.
    #[doc(hidden)]
    pub fn finish_typed_reads(&mut self, patience: std::time::Duration) -> bool {
        let Some(typed) = self.typed.as_mut() else {
            return false;
        };
        // An answer is finished once its rows' profile, read after them, has
        // landed too.
        let answered =
            |t: &TypedReads| (t.current().is_some() && !t.profiling()) || t.refusal().is_some();
        typed.ask();
        let deadline = std::time::Instant::now() + patience;
        loop {
            typed.poll();
            if answered(typed) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Read the part of the statement at the form's caret now and wait, for
    /// up to `patience`, until its rows and their profile have landed or it
    /// was refused. True when the caret is in no part or it has answered — a
    /// test hook.
    #[doc(hidden)]
    pub fn finish_typed_part_read(&mut self, patience: std::time::Duration) -> bool {
        let Some(typed) = self.typed.as_mut() else {
            return false;
        };
        typed.ask_part();
        let deadline = std::time::Instant::now() + patience;
        loop {
            typed.poll();
            if typed.part_answered() {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
