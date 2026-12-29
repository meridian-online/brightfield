//! **The marks' commands**: a key for each mark on the cursor's row, and a short
//! list, opened by a key or a click, that marks every row the grid shows or
//! shows the marked rows alone. The marks themselves are
//! [`crate::row_marks`]'s.

use meridian_egui::{ModalChrome, ModalLayer};

use super::{chrome, CanvasHolds, MeridianApp, Severity, Toast};
use crate::column_header::thousands;
use crate::data_file::{ROWS, SOURCE};
use crate::row_marks::{Mark, Showing, MARK_ROWS, SHOW_MARKED};

/// What a row of the list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Mark the rows shown, or with `None` take their marks off.
    Mark(Option<Mark>),
    /// Show these rows, or with `None` the unmarked beside them.
    Show(Option<Showing>),
}

/// The open list.
#[derive(Debug)]
pub(super) struct MarksSheet {
    title: &'static str,
    enter: &'static str,
    said: String,
    rows: Vec<(String, Act)>,
    selected: usize,
}

impl MeridianApp {
    /// **Put the marks of the table the grid is on on the document**, for this
    /// frame's keys and draw, and keep their count.
    pub(super) fn sync_marks(&mut self, ctx: &egui::Context) {
        // Over the graph no grid is in front, and the marks wait for it.
        if self.graph_on_canvas() {
            return;
        }
        let on = self
            .marked_table()
            .and_then(|table| Some((self.held_protocol_dir()?, table)));
        self.charts.doc.row_marks.attach(on);
        self.charts.doc.read_key_columns();
        self.charts.doc.count_marks(ctx);
    }

    /// The table whose rows the grid draws, by the name its marks are kept
    /// under.
    ///
    /// It is read off the source the rows come from, since a chart may read
    /// several tables and a split draws one of them. A session over a copy of
    /// one table's rows names no table, and the canvas says which it is.
    fn marked_table(&self) -> Option<String> {
        let front = self.operation_context().in_front?;
        if !front.loaded {
            return None;
        }
        let model = &self.protocol.doc.model;
        let read = self
            .charts
            .doc
            .live_dashboard()
            .and_then(|live| {
                Some(crate::flat_cast::own_source(
                    live.spec(),
                    live.rows_source()?,
                ))
            })
            // The names a copy of one table's rows is read under.
            .filter(|source| source != SOURCE && source != ROWS)
            .and_then(|source| model.node_of_step_table(&source));
        let on_canvas = match self.canvas_holds() {
            CanvasHolds::Dashboard { table, .. } | CanvasHolds::Draft { table } => Some(table),
            _ => None,
        };
        let Some(label) = read.or(on_canvas).and_then(|node| model.label_of(node)) else {
            return (!front.table.is_empty()).then_some(front.table);
        };
        let folded = label.to_lowercase();
        // The opened table goes by its own name, and a step's by the one its
        // grid does.
        if let Some(opened) = model.source().filter(|s| s.name.to_lowercase() == folded) {
            return Some(opened.name.clone());
        }
        let step = model.generated().and_then(|made| {
            crate::generated::find_step_for_label(&made.steps, &folded, |step| {
                model.is_typed(&step.name)
            })
        });
        match step {
            Some(step) => crate::generated::step_display_table(step),
            None => Some(label.to_owned()),
        }
    }

    /// **Carry out `verb`**, one of [`crate::row_marks::MARK_VERBS`]: mark the
    /// cursor's row, or open the list. Answers whether it did.
    pub(super) fn mark_verb(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        if let Some(brightfield_keys::Availability::Missing(sentence)) = self.availability_of(verb)
        {
            self.toasts.push(Toast::new(Severity::Info, sentence));
            ctx.request_repaint();
            return false;
        }
        ctx.request_repaint();
        if let Some(mark) = Mark::of_verb(verb) {
            if self.refuse_if_the_folder_is_gone(ctx) {
                return false;
            }
            let marked = self.charts.doc.mark_cursor_row(mark);
            return self.say_marked(marked);
        }
        let marks = self.charts.doc.row_marks();
        let counts = marks.counts();
        let sheet = match verb {
            MARK_ROWS => {
                let shown = self.charts.doc.grid_drawn().map_or(0, |drawn| drawn.rows);
                let mut rows: Vec<(String, Act)> = Mark::ALL
                    .into_iter()
                    .map(|mark| (mark.title().to_owned(), Act::Mark(Some(mark))))
                    .collect();
                rows.push(("No marks".to_owned(), Act::Mark(None)));
                MarksSheet {
                    title: "Mark the rows shown",
                    enter: "mark",
                    said: format!(
                        "Every row the grid shows is marked: {} in all.",
                        thousands(shown)
                    ),
                    rows,
                    selected: 0,
                }
            }
            SHOW_MARKED => {
                let mut rows = vec![("Every row".to_owned(), Act::Show(None))];
                let mut offer = |title: &str, showing: Showing| {
                    let count = counts.of(showing.mark());
                    rows.push((
                        format!("{title} \u{b7} {}", thousands(count)),
                        Act::Show(Some(showing)),
                    ));
                };
                offer("Marked", Showing::Any);
                for mark in Mark::ALL {
                    offer(mark.title(), Showing::Only(mark));
                }
                // The list opens on the way out while marked rows are shown
                // alone, and on the marked rows otherwise.
                let selected = usize::from(marks.showing().is_none());
                MarksSheet {
                    title: "Show marked rows",
                    enter: "show",
                    said: "Choose which rows the grid shows.".to_owned(),
                    rows,
                    selected,
                }
            }
            _ => return false,
        };
        self.overlay = Some(super::Overlay::Marks(sheet));
        true
    }

    /// Say what marking came to, and answer whether it marked.
    fn say_marked(&mut self, marked: Result<String, String>) -> bool {
        let ok = marked.is_ok();
        self.toasts.push(match marked {
            Ok(said) => Toast::new(Severity::Success, said),
            Err(why) => Toast::new(Severity::Info, why),
        });
        ok
    }

    /// The rows of the open list: a test hook.
    #[must_use]
    pub fn marks_choices(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(super::Overlay::Marks(sheet)) => {
                Some(sheet.rows.iter().map(|(label, _)| label.clone()).collect())
            }
            _ => None,
        }
    }

    /// **Draw the list** and carry out the row taken: a click takes a row, the
    /// arrows move the choice and Enter takes it, and Esc or the backdrop
    /// closes it. Answers whether it closes.
    pub(super) fn marks_ui(&mut self, ctx: &egui::Context, sheet: &mut MarksSheet) -> bool {
        use egui::{Key, Modifiers};
        let (enter, down, up) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
            )
        });
        if down {
            sheet.selected = (sheet.selected + 1).min(sheet.rows.len().saturating_sub(1));
        }
        if up {
            sheet.selected = sheet.selected.saturating_sub(1);
        }
        let layer = ModalChrome::new()
            .title(sheet.title)
            .enter_hint(sheet.enter)
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-marks", &layer, |ui| {
            use meridian_egui::MeridianUi as _;
            let sem = meridian_design::semantic(ui.visuals().dark_mode);
            ui.label(egui::RichText::new(&sheet.said).color(chrome::colour(sem.text.secondary)));
            ui.add_space(ui.tokens().section_gap);
            let mut taken = None;
            for (at, (label, _)) in sheet.rows.iter().enumerate() {
                if chrome::selectable_row(ui, sheet.selected == at, label).clicked() {
                    taken = Some(at);
                }
            }
            taken
        });
        let taken = shown.inner.or(enter.then_some(sheet.selected));
        let Some((_, act)) = taken.and_then(|at| sheet.rows.get(at)) else {
            return shown.dismissed;
        };
        match *act {
            Act::Mark(mark) => {
                if !self.refuse_if_the_folder_is_gone(ctx) {
                    let marked = self.charts.doc.mark_rows_shown(mark);
                    self.say_marked(marked);
                }
            }
            Act::Show(showing) => {
                if let Err(why) = self.charts.doc.show_marked_rows(showing) {
                    self.toasts.push(Toast::new(Severity::Info, why));
                }
            }
        }
        ctx.request_repaint();
        true
    }
}
