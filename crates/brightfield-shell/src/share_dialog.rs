//! The Save a copy to share dialog: drawing only, called from the window.
//!
//! Lists what will travel in the Protocol archive (sources with their fate
//! and size, any credentials that stay behind, and the last run's results),
//! surfaces any refusal in a Warning [`Callout`] pointing to shared storage
//! and Managed datasets, offers bringing small outside files into the Protocol
//! folder first, and gates the primary Save button behind one explicit reason
//! when the Protocol is not yet shareable.

use std::path::PathBuf;

use brightfield_workbench::chrome;
use brightfield_workbench::subject::RunState;
use meridian_design::{semantic, Role};
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Popover, Weight};

use crate::protocol::human_bytes;
use crate::share_protocol::{Credential, Fate, SharePlan};

/// The reason Save gives when the Protocol has not been run since its steps
/// last changed.
pub const RUN_TO_SHARE_REASON: &str = "Run the Protocol to share it.";

/// The reason Save gives while small outside files still need bringing in.
pub const BRING_IN_FIRST_REASON: &str = "Bring the files in first.";

/// Label on the Managed datasets door link shown beside a blocker callout.
pub const MANAGED_DATASETS_LABEL: &str = "Managed datasets \u{2197}";

/// Detail copy shown beside each declared secret env var in the Share dialog.
pub const KEYCHAIN_SECRET_DETAIL: &str =
    "Stays here: stored in your Keychain (only its name travels, in the Protocol file)";

/// Plain-language sentence explaining restricted mode and Trust in the Share dialog.
pub const TRUST_STATE_EXPLANATION: &str = "Shared Protocols open in restricted mode so your \
    recipient can inspect steps and charts safely, and nothing runs until they click Trust.";

/// Geometry and text of one summary row in the Share dialog, for layout verification.
#[derive(Debug, Clone)]
pub struct ShareSummaryRowDrawn {
    /// Item name (source path or URL, credential, or `"Results"`).
    pub item: String,
    /// Formatted file size, or empty when the item has no local size.
    pub size: String,
    /// Status text describing what travels or stays behind.
    pub status: String,
    /// Bounding rect of the item column cell.
    pub item_rect: egui::Rect,
    /// Bounding rect of the size column cell.
    pub size_rect: egui::Rect,
    /// Bounding rect of the status column cell.
    pub status_rect: egui::Rect,
}

/// Live state held by the window while the Save a copy to share dialog is open.
#[derive(Debug, Clone)]
pub struct ShareDialogState {
    /// The Protocol folder being shared.
    pub dir: PathBuf,
    /// The share plan computed for [`Self::dir`].
    pub plan: SharePlan,
    /// The Protocol's current run state when the dialog opened or last refreshed.
    pub run_state: RunState,
    /// Error from the last bring-in attempt, if any.
    pub bring_in_error: Option<String>,
}

/// Geometry and button state drawn on the last frame the Share dialog was open,
/// for tests to locate buttons and read the Save button's unavailable reason.
#[derive(Debug, Clone, Default)]
pub struct ShareDialogDrawn {
    /// Column header cell rects (`[Item, Size, Status]`) for the summary table.
    pub summary_header_rects: Option<[egui::Rect; 3]>,
    /// Summary rows drawn in the aligned Item / Size / Status table.
    pub summary_rows: Vec<ShareSummaryRowDrawn>,
    /// Bounding rect of the primary Save button.
    pub save_rect: Option<egui::Rect>,
    /// Why Save is unavailable on this frame, if any.
    pub save_unavailable: Option<String>,
    /// Bounding rect of the "Bring ... into ..." button, when shown.
    pub bring_in_rect: Option<egui::Rect>,
    /// Bounding rect of the "Managed datasets ↗" button, when shown.
    pub managed_datasets_rect: Option<egui::Rect>,
    /// Bounding rect of the Cancel button.
    pub cancel_rect: Option<egui::Rect>,
}

/// The action the user chose inside the Share dialog on this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareDialogAction {
    /// Nothing was clicked this frame.
    #[default]
    None,
    /// Save the Protocol archive.
    Save,
    /// Bring the small outside files into the Protocol folder and re-run.
    BringIn,
    /// Open the early-access page for Managed datasets (`early-access-dataset`).
    ManagedDatasets,
    /// Close the dialog without writing anything.
    Cancel,
}

/// What [`show`] returned for one frame.
#[derive(Debug, Clone, Default)]
pub struct ShareDialogOutput {
    /// The action clicked on this frame, if any.
    pub action: ShareDialogAction,
    /// Where the dialog's controls landed on this frame.
    pub drawn: ShareDialogDrawn,
}

/// Why the dialog's primary Save button is unavailable, or `None` when Save is
/// ready.
///
/// Precedence: a blocker (too-large file, outside dotenv or other refused
/// path) comes first because running would not unblock it; files to bring in
/// come next because bringing them in runs the Protocol; a non-current or
/// in-progress run comes last.
#[must_use]
pub fn save_unavailable_reason(
    plan: &SharePlan,
    run_state: RunState,
    running: bool,
) -> Option<String> {
    if let Some(blocker) = plan.blocker() {
        return Some(blocker);
    }
    if !plan.to_bring_in().is_empty() {
        return Some(BRING_IN_FIRST_REASON.to_string());
    }
    if running || !run_state.is_current() {
        return Some(RUN_TO_SHARE_REASON.to_string());
    }
    None
}

/// Build the warning callout body explaining why a blocked Protocol cannot
/// travel and what the analyst can do instead.
fn blocker_body(plan: &SharePlan) -> String {
    let too_large: Vec<String> = plan
        .sources
        .iter()
        .filter(|s| s.fate == Fate::TooLarge)
        .map(|s| match s.bytes {
            Some(bytes) => format!("{} ({})", s.label, human_bytes(bytes)),
            None => s.label.clone(),
        })
        .collect();
    if too_large.is_empty() {
        "The recipient's copy could not read this data from where it is now. Move it inside the \
         Protocol's folder, put the data in storage both of you can read (https, S3), or use \
         Managed datasets."
            .to_string()
    } else {
        let joined = too_large.join(", ");
        let verb = if too_large.len() == 1 { "is" } else { "are" };
        format!(
            "{joined} {verb} over the 10 MB limit and stored only on this computer, so the \
             recipient's copy could not read it. Put the data in storage both of you can read \
             (https, S3), or use Managed datasets."
        )
    }
}

/// One row in the Share dialog's aligned summary table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SummaryRow {
    item: String,
    size: String,
    status: String,
    warning: bool,
}

/// Build the summary rows for `plan` with separate Item, Size, and Status columns and no
/// separator dots.
fn build_summary_rows(plan: &SharePlan) -> Vec<SummaryRow> {
    let mut rows = Vec::with_capacity(plan.sources.len() + plan.credentials.len() + 1);
    for source in &plan.sources {
        let size = source.bytes.map(human_bytes).unwrap_or_default();
        let (status, warning) = match source.fate {
            Fate::Reference => ("Travels as a reference".to_string(), false),
            Fate::Travels => ("Travels in the folder".to_string(), false),
            Fate::BringIn => ("Outside the folder; bring in to travel".to_string(), false),
            Fate::TooLarge => ("Over 10 MB, cannot travel".to_string(), true),
        };
        rows.push(SummaryRow {
            item: source.label.clone(),
            size,
            status,
            warning,
        });
    }
    for cred in &plan.credentials {
        match cred {
            Credential::Stays(path) => rows.push(SummaryRow {
                item: path.clone(),
                size: String::new(),
                status: "Stays here: credentials".to_string(),
                warning: false,
            }),
            Credential::Refused(path) => rows.push(SummaryRow {
                item: path.clone(),
                size: String::new(),
                status: "Outside the folder, cannot travel".to_string(),
                warning: true,
            }),
            Credential::KeychainDeclared { env_var } => rows.push(SummaryRow {
                item: env_var.clone(),
                size: String::new(),
                status: KEYCHAIN_SECRET_DETAIL.to_string(),
                warning: false,
            }),
        }
    }
    rows.push(SummaryRow {
        item: "Results".to_string(),
        size: human_bytes(plan.results_bytes),
        status: "Last run's results travel".to_string(),
        warning: false,
    });
    rows
}

/// Draw the body of the Save a copy to share modal card.
#[must_use]
pub fn show(ui: &mut egui::Ui, state: &ShareDialogState, running: bool) -> ShareDialogOutput {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let mut output = ShareDialogOutput::default();

    let primary_ink = chrome::colour(sem.text.primary);
    let secondary_ink = chrome::colour(sem.text.secondary);
    let muted_ink = chrome::colour(sem.text.muted);
    let warning_ink = chrome::colour(sem.role(Role::Warning).foreground.base);
    let divider_ink = chrome::colour(sem.borders.divider_overlay);

    // Sources, credentials and results table: aligned Item, Size, and Status columns without
    // separator dots.
    let rows = build_summary_rows(&state.plan);
    let cols = SummaryColumns::for_width(ui.available_width(), t.space[4]);

    output.drawn.summary_header_rects = Some(summary_header_row(ui, cols, muted_ink));
    let (rule_rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    if ui.is_rect_visible(rule_rect) {
        ui.painter()
            .rect_filled(rule_rect, meridian_design::radius::NONE, divider_ink);
    }
    ui.add_space(t.space[2]);

    egui::ScrollArea::vertical()
        .id_salt("bf-share-dialog-summary")
        .max_height(240.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for row in &rows {
                let status_ink = if row.warning {
                    warning_ink
                } else {
                    secondary_ink
                };
                let drawn = summary_entry_row(ui, row, cols, [primary_ink, muted_ink, status_ink]);
                output.drawn.summary_rows.push(drawn);
            }
        });

    // Explain restricted mode and Trust in one plain sentence.
    ui.add_space(t.space[3]);
    ui.add(
        egui::Label::new(
            egui::RichText::new(TRUST_STATE_EXPLANATION)
                .small()
                .color(secondary_ink),
        )
        .wrap(),
    );

    // Blocker Warning Callout and Managed datasets link.
    let blocker = state.plan.blocker();
    if let Some(title) = blocker.as_deref() {
        ui.add_space(t.section_gap);
        let body = blocker_body(&state.plan);
        Callout::new(CalloutTone::Warning, title)
            .body(&body)
            .show(ui);
        ui.add_space(t.space[2]);
        let link = button(
            ui,
            Button::new(MANAGED_DATASETS_LABEL).weight(Weight::Quiet),
        );
        output.drawn.managed_datasets_rect = Some(link.response.rect);
        if link.clicked {
            output.action = ShareDialogAction::ManagedDatasets;
        }
    }

    // Bring small outside files into the Protocol folder first.
    let to_bring_in = state.plan.to_bring_in();
    if blocker.is_none() && !to_bring_in.is_empty() {
        ui.add_space(t.section_gap);
        let count = to_bring_in.len();
        let noun = if count == 1 { "file" } else { "files" };
        let bring_label = format!(
            "Bring {count} {noun} into {} ({})",
            state.plan.name,
            human_bytes(state.plan.bring_in_bytes())
        );
        let mut bring_btn = Button::new(&bring_label);
        if running {
            bring_btn = bring_btn.unavailable("Wait for the run to finish.");
        }
        let bring = button(ui, bring_btn);
        output.drawn.bring_in_rect = Some(bring.response.rect);
        if bring.clicked {
            output.action = ShareDialogAction::BringIn;
        }
        if let Some(anchor) = bring.pointed_unavailable {
            let _ = Popover::show_reason(
                ui.ctx(),
                "share-dialog-bring-in-reason",
                anchor,
                "Wait for the run to finish.",
                None,
            );
        }
        if running {
            ui.add_space(t.space[1]);
            ui.add(
                egui::Label::new(
                    egui::RichText::new("Wait for the run to finish.")
                        .small()
                        .color(secondary_ink),
                )
                .wrap(),
            );
        }
        ui.add_space(t.space[1]);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "The original files stay where they are, and the Protocol reads its own \
                     copies from then on.",
                )
                .small()
                .color(secondary_ink),
            )
            .wrap(),
        );
    }

    if let Some(err) = state.bring_in_error.as_deref() {
        ui.add_space(t.section_gap);
        Callout::new(CalloutTone::Warning, "Could not bring files in")
            .body(err)
            .show(ui);
    }

    // Footer: Save (primary) and Cancel, plus the Save unavailable reason when not already in a callout.
    let save_reason = save_unavailable_reason(&state.plan, state.run_state, running);
    output.drawn.save_unavailable = save_reason.clone();

    ui.add_space(t.section_gap);
    if blocker.is_none() {
        if let Some(reason) = save_reason.as_deref() {
            ui.add(
                egui::Label::new(egui::RichText::new(reason).small().color(secondary_ink)).wrap(),
            );
            ui.add_space(t.space[2]);
        }
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.control_gap;
        let mut save_btn = Button::new("Save").weight(Weight::Primary);
        if let Some(reason) = save_reason.as_deref() {
            save_btn = save_btn.unavailable(reason);
        }
        let save = button(ui, save_btn);
        output.drawn.save_rect = Some(save.response.rect);
        if save.clicked {
            output.action = ShareDialogAction::Save;
        }
        if let (Some(anchor), Some(reason)) = (save.pointed_unavailable, save_reason.as_deref()) {
            let _ =
                Popover::show_reason(ui.ctx(), "share-dialog-save-reason", anchor, reason, None);
        }

        let cancel = button(ui, Button::new("Cancel"));
        output.drawn.cancel_rect = Some(cancel.response.rect);
        if cancel.clicked {
            output.action = ShareDialogAction::Cancel;
        }
    });

    output
}

/// Shared column widths for the Share dialog's aligned summary table.
#[derive(Debug, Clone, Copy)]
struct SummaryColumns {
    item_w: f32,
    size_w: f32,
    status_w: f32,
    col_gap: f32,
}

impl SummaryColumns {
    fn for_width(avail: f32, col_gap: f32) -> Self {
        let size_w = 72.0_f32.min((avail * 0.2).max(56.0));
        let rest = (avail - size_w - 2.0 * col_gap).max(160.0);
        let item_w = (rest * 0.44).clamp(110.0, 220.0);
        let status_w = (avail - item_w - size_w - 2.0 * col_gap).max(110.0);
        Self {
            item_w,
            size_w,
            status_w,
            col_gap,
        }
    }
}

/// Column headers for the Share dialog summary table (`Item`, `Size`, `Status`), returning
/// `[item_rect, size_rect, status_rect]` so tests can verify header-to-column alignment.
fn summary_header_row(
    ui: &mut egui::Ui,
    cols: SummaryColumns,
    muted_ink: egui::Color32,
) -> [egui::Rect; 3] {
    let t = ui.tokens();
    let header_text = |text: &str| {
        egui::RichText::new(text)
            .font(crate::protocol::caption_font())
            .color(muted_ink)
    };
    let mut item_rect = egui::Rect::NOTHING;
    let mut size_rect = egui::Rect::NOTHING;
    let mut status_rect = egui::Rect::NOTHING;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let item_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.item_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(cols.item_w);
                ui.label(header_text("Item"));
            },
        );
        item_rect = item_resp.response.rect;
        ui.add_space(cols.col_gap);
        let size_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.size_w, 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.set_width(cols.size_w);
                ui.label(header_text("Size"));
            },
        );
        size_rect = size_resp.response.rect;
        ui.add_space(cols.col_gap);
        let status_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.status_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(cols.status_w);
                ui.label(header_text("Status"));
            },
        );
        status_rect = status_resp.response.rect;
    });
    ui.add_space(t.space[1]);
    [item_rect, size_rect, status_rect]
}

/// One aligned row in the dialog's travel table: item, right-aligned size, and wrapped status.
fn summary_entry_row(
    ui: &mut egui::Ui,
    row: &SummaryRow,
    cols: SummaryColumns,
    inks: [egui::Color32; 3],
) -> ShareSummaryRowDrawn {
    let t = ui.tokens();
    let [primary_ink, size_ink, status_ink] = inks;
    let mut item_rect = egui::Rect::NOTHING;
    let mut size_rect = egui::Rect::NOTHING;
    let mut status_rect = egui::Rect::NOTHING;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let item_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.item_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(cols.item_w);
                ui.add(egui::Label::new(egui::RichText::new(&row.item).color(primary_ink)).wrap());
            },
        );
        item_rect = item_resp.response.rect;
        ui.add_space(cols.col_gap);
        let size_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.size_w, 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.set_width(cols.size_w);
                ui.label(egui::RichText::new(&row.size).small().color(size_ink));
            },
        );
        size_rect = size_resp.response.rect;
        ui.add_space(cols.col_gap);
        let status_resp = ui.allocate_ui_with_layout(
            egui::vec2(cols.status_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(cols.status_w);
                ui.add(
                    egui::Label::new(egui::RichText::new(&row.status).small().color(status_ink))
                        .wrap(),
                );
            },
        );
        status_rect = status_resp.response.rect;
    });
    ui.add_space(t.space[2]);
    ShareSummaryRowDrawn {
        item: row.item.clone(),
        size: row.size.clone(),
        status: row.status.clone(),
        item_rect,
        size_rect,
        status_rect,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share_protocol::{plan, SEED_LIMIT};

    fn make_temp_protocol(manifest: &str, files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join(arc::spec::MANIFEST_FILENAME), manifest).expect("manifest");
        for (rel, bytes) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(path, bytes).expect("file");
        }
        dir
    }

    #[test]
    fn save_unavailable_reason_checks_blocker_then_bring_in_then_run_state() {
        let dir = make_temp_protocol(
            "name: fresh\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[
                ("data/a.csv", b"x\n1\n"),
                (
                    "models/s.sql",
                    b"CREATE TABLE s AS SELECT * FROM read_csv('data/a.csv');",
                ),
            ],
        );
        let p = plan(dir.path()).expect("plan");
        assert_eq!(save_unavailable_reason(&p, RunState::Fresh, false), None);
        assert_eq!(
            save_unavailable_reason(&p, RunState::StaleOwnEdit, false).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );
        assert_eq!(
            save_unavailable_reason(&p, RunState::NeverRun, false).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );
        assert_eq!(
            save_unavailable_reason(&p, RunState::Fresh, true).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );

        // Outside small file: Bring in first even if stale.
        let outside = tempfile::tempdir().expect("outside");
        let small = outside.path().join("small.csv");
        std::fs::write(&small, b"x\n1\n").expect("small");
        let bring_dir = make_temp_protocol(
            "name: bring\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[(
                "models/s.sql",
                format!(
                    "CREATE TABLE s AS SELECT * FROM read_csv('{}');",
                    small.display()
                )
                .as_bytes(),
            )],
        );
        let bring_plan = plan(bring_dir.path()).expect("bring plan");
        assert_eq!(
            save_unavailable_reason(&bring_plan, RunState::NeverRun, false).as_deref(),
            Some(BRING_IN_FIRST_REASON)
        );

        // Too-large file: blocker wins over bring-in and run state.
        let big = outside.path().join("huge.csv");
        let f = std::fs::File::create(&big).expect("big");
        f.set_len(SEED_LIMIT + 1).expect("set_len");
        let blocked_dir = make_temp_protocol(
            "name: blocked\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[(
                "models/s.sql",
                format!(
                    "CREATE TABLE s AS SELECT * FROM read_csv('{}');",
                    big.display()
                )
                .as_bytes(),
            )],
        );
        let blocked_plan = plan(blocked_dir.path()).expect("blocked plan");
        assert_eq!(
            save_unavailable_reason(&blocked_plan, RunState::NeverRun, false).as_deref(),
            Some("huge.csv cannot travel.")
        );
    }

    #[test]
    fn summary_rows_align_size_and_status_without_separator_dots_and_explain_trust() {
        let dir = make_temp_protocol(
            "name: aligned\nengine: duckdb\ndotenv:\n  - .env\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[
                ("data/a.csv", b"x\n1\n2\n3\n"),
                (".env", b"API_KEY=demo\n"),
                (
                    "models/s.sql",
                    b"CREATE TABLE s AS SELECT * FROM read_csv('data/a.csv');",
                ),
            ],
        );
        let share_plan = plan(dir.path()).expect("plan");
        let state = ShareDialogState {
            dir: dir.path().to_path_buf(),
            plan: share_plan,
            run_state: RunState::Fresh,
            bring_in_error: None,
        };
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(560.0, 520.0),
            )),
            ..Default::default()
        };
        let mut drawn_out = ShareDialogOutput::default();
        let full = ctx.run_ui(raw, |ui| {
            crate::design::apply(ui.ctx(), crate::design::Mode::Light);
            egui::CentralPanel::default().show(ui, |ui| {
                drawn_out = show(ui, &state, false);
            });
        });

        let [hdr_item, hdr_size, hdr_status] = drawn_out
            .drawn
            .summary_header_rects
            .expect("summary headers drew");
        let rows = &drawn_out.drawn.summary_rows;
        assert_eq!(rows.len(), 3, "data/a.csv, .env, and Results");
        assert!(
            (hdr_item.left() - rows[0].item_rect.left()).abs() < 1.0,
            "Item header left edge drifted: {} vs {}",
            hdr_item.left(),
            rows[0].item_rect.left()
        );
        assert!(
            (hdr_size.left() - rows[0].size_rect.left()).abs() < 1.0
                && (hdr_size.right() - rows[0].size_rect.right()).abs() < 1.0,
            "Size header does not align with size column: {hdr_size:?} vs {:?}",
            rows[0].size_rect
        );
        assert!(
            (hdr_status.left() - rows[0].status_rect.left()).abs() < 1.0,
            "Status header left edge drifted: {} vs {}",
            hdr_status.left(),
            rows[0].status_rect.left()
        );
        for row in rows {
            assert!(
                !row.item.contains('\u{00b7}')
                    && !row.size.contains('\u{00b7}')
                    && !row.status.contains('\u{00b7}'),
                "separator dot leaked into summary row: {row:?}"
            );
            assert!(
                row.item_rect.right() <= row.size_rect.left() + 0.5,
                "item and size columns overlap: {row:?}"
            );
            assert!(
                row.size_rect.right() <= row.status_rect.left() + 0.5,
                "size and status columns overlap: {row:?}"
            );
        }
        let first_size_left = rows[0].size_rect.left();
        let first_status_left = rows[0].status_rect.left();
        for row in &rows[1..] {
            assert!(
                (row.size_rect.left() - first_size_left).abs() < 1.0,
                "size column left edge drifted: {} vs {}",
                row.size_rect.left(),
                first_size_left
            );
            assert!(
                (row.status_rect.left() - first_status_left).abs() < 1.0,
                "status column left edge drifted: {} vs {}",
                row.status_rect.left(),
                first_status_left
            );
        }
        assert!(
            !rows[0].size.is_empty() && !rows[2].size.is_empty(),
            "local file and Results rows carry sizes"
        );
        assert!(
            rows[1].size.is_empty(),
            "credentials row leaves size column blank"
        );

        let mut texts = Vec::new();
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                _ => {}
            }
        }
        for clipped in &full.shapes {
            collect(&clipped.shape, &mut texts);
        }
        let joined = texts.join("\n");
        assert!(
            joined.contains(TRUST_STATE_EXPLANATION),
            "Trust explanation missing from Share dialog:\n{joined}"
        );
        assert!(
            !joined.contains('\u{00b7}'),
            "separator dot leaked into Share dialog text:\n{joined}"
        );
    }
}
