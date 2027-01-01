//! What a finished run changed in the data: each table's row count beside its count in the run
//! before, and the sheet over the canvas that says so.
//!
//! The counts are the ones the two runs' records hold. A record holds how many rows a table had
//! and not which, so the sheet says how many more or fewer there are and never which rows are new.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use brightfield_model::profile_model::thousands;
use brightfield_protocol::contract::{ChecksSummary, ContractAssetKind, Outcome};
use brightfield_protocol::contract_graph::ContractView;
use brightfield_protocol::graph::AssetId;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing, typography};

use crate::design::Mode;

/// The word on the sheet's button that puts it away.
pub const CLOSE_LABEL: &str = "Close";

/// What the button says on hover.
pub const CLOSE_HOVER: &str = "Close what the run changed";

/// How tall one table's row is.
const ROW_HEIGHT: f32 = 28.0;

/// How thick a table's bar is.
const BAR_HEIGHT: f32 = 10.0;

/// The narrowest a grown or shrunk part of a bar is drawn, so a small change still shows.
const LEAST_PART: f32 = 2.0;

/// The most of the canvas the sheet takes. A longer list of tables scrolls inside it.
const MOST_OF_CANVAS: f32 = 0.4;

/// The room left under the sheet below which it is not drawn, so what the canvas holds stays
/// usable.
const LEAST_BELOW: f32 = 200.0;

/// The sheet width under which the bars are left out and the names and figures keep the room.
const LEAST_WIDTH_FOR_BARS: f32 = 480.0;

/// One table of a finished run, and its row count in the run before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableChange {
    /// The table's name.
    pub table: String,
    /// Its row count in the run before; `None` where that run's record counts no such table, or
    /// there is no run before.
    pub before: Option<u64>,
    /// Whether that run's record lists the table and gives it no count, as where a condition
    /// left its step out. Such a table is not a new one.
    pub uncounted: bool,
    /// Its row count in this run.
    pub after: u64,
}

impl TableChange {
    /// Whether the table has another row count than it had.
    #[must_use]
    pub fn moved(&self) -> bool {
        self.before.is_some_and(|before| before != self.after)
    }

    /// Whether the run before had no such table. Said only of a run with one before it.
    const fn is_new(&self) -> bool {
        self.before.is_none() && !self.uncounted
    }

    /// The counts, as the row writes them: `12,927 to 14,132`, or the one count.
    #[must_use]
    pub fn counts(&self) -> String {
        match self.before {
            Some(before) if before != self.after => {
                format!("{} to {}", thousands(before), thousands(self.after))
            }
            _ => rows_words(self.after),
        }
    }

    /// The difference, as the row writes it. `earlier` is whether there was a run before. A
    /// count that has not moved is said to be the same count and not the same rows, since the
    /// records do not say whether the rows themselves changed.
    #[must_use]
    pub fn difference(&self, earlier: bool) -> String {
        match self.before {
            Some(before) if self.after > before => format!("+{}", thousands(self.after - before)),
            Some(before) if self.after < before => {
                format!("\u{2212}{}", thousands(before - self.after))
            }
            Some(_) => "same count".to_string(),
            None if self.uncounted => "no earlier count".to_string(),
            None if earlier => "new table".to_string(),
            None => String::new(),
        }
    }
}

/// The run a finished run is compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Earlier {
    /// The newest earlier run that finished well, by when it finished, where its record says.
    Run(Option<chrono::DateTime<chrono::FixedOffset>>),
    /// Earlier runs are recorded and none of them finished well.
    OnlyFailed,
    /// The run before is recorded, and its record cannot be read.
    Unread,
    /// No earlier run is recorded.
    None,
}

/// What a finished run changed in a Protocol's tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunChanges {
    /// The Protocol's folder.
    pub dir: PathBuf,
    /// The run it is compared with.
    pub earlier: Earlier,
    /// Each table the run made or found current, sources first.
    pub tables: Vec<TableChange>,
    /// How the run's checks fared.
    pub checks: ChecksSummary,
}

impl RunChanges {
    /// What the run recorded at `record`, of the Protocol in `dir`, changed since the run before:
    /// the newest earlier run of that Protocol that finished well and that Brightfield did not
    /// start itself as a preview. A run recorded after it, by another window, is not one. `None` where the record cannot be read, the run failed, or it
    /// counted no table.
    #[must_use]
    pub fn read(dir: &Path, record: &Path) -> Option<Self> {
        let latest = brightfield_protocol::load_contract(record).ok()?;
        let earlier = crate::run::whole_run_paths_newest_first(dir)
            .into_iter()
            .skip_while(|path| path.file_name() != record.file_name())
            .skip(1)
            .map(|path| {
                brightfield_protocol::load_contract(&path)
                    .inspect_err(|e| eprintln!("{} could not be read: {e}", path.display()))
                    .ok()
            });
        Self::between(dir, &latest, earlier)
    }

    /// [`Self::read`] over records already read, `earlier` newest first, with `None` for one that
    /// could not be.
    #[must_use]
    pub fn between(
        dir: &Path,
        latest: &ContractView,
        earlier: impl IntoIterator<Item = Option<ContractView>>,
    ) -> Option<Self> {
        if latest.run.outcome != Outcome::Success {
            return None;
        }
        let mut before = None;
        let mut failed = false;
        let mut unread = false;
        for view in earlier {
            let Some(view) = view else {
                unread = true;
                break;
            };
            if view.run.protocol != latest.run.protocol || view.run.run_id == latest.run.run_id {
                continue;
            }
            if view.run.outcome == Outcome::Success {
                before = Some(view);
                break;
            }
            failed = true;
        }
        let counted: BTreeMap<AssetId, u64> = before
            .as_ref()
            .map(|view| table_counts(view).collect())
            .unwrap_or_default();
        let mut tables: Vec<TableChange> = table_counts(latest)
            .map(|(id, after)| TableChange {
                table: latest
                    .graph
                    .nodes
                    .get(&id)
                    .map_or_else(|| id.clone(), |node| node.label.clone()),
                before: counted.get(&id).copied(),
                uncounted: !counted.contains_key(&id)
                    && before
                        .as_ref()
                        .is_some_and(|view| view.assets.contains_key(&id)),
                after,
            })
            .collect();
        if tables.is_empty() {
            return None;
        }
        // The title names the largest change, so its table is the first row; then the tables the
        // run before did not have, then those whose count stood still. Equals keep the run's order,
        // which is all a first run has.
        if before.is_some() {
            tables.sort_by_key(|t| {
                let by = t.before.map(|b| b.abs_diff(t.after));
                (by == Some(0), by.is_none(), std::cmp::Reverse(by))
            });
        }
        let earlier = match &before {
            Some(view) => Earlier::Run(
                view.run
                    .finished_at
                    .as_deref()
                    .or(view.run.started_at.as_deref())
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()),
            ),
            None if unread => Earlier::Unread,
            None if failed => Earlier::OnlyFailed,
            None => Earlier::None,
        };
        Some(Self {
            dir: dir.to_path_buf(),
            earlier,
            tables,
            checks: latest.run.checks,
        })
    }

    /// Whether there was a run before to compare with.
    #[must_use]
    pub const fn has_earlier(&self) -> bool {
        matches!(self.earlier, Earlier::Run(_))
    }

    /// The sheet's title: the largest change in a row count, the first of equals. With none, the
    /// tables the run before did not have, or that every count is the same. With no run before,
    /// that this is the first.
    #[must_use]
    pub fn title(&self) -> String {
        match self.earlier {
            Earlier::None => return "First run".to_string(),
            Earlier::OnlyFailed => return "First run to finish".to_string(),
            Earlier::Unread => return "The run finished".to_string(),
            Earlier::Run(_) => {}
        }
        let mut lead: Option<(&TableChange, u64)> = None;
        for change in &self.tables {
            let by = change.before.map_or(0, |b| b.abs_diff(change.after));
            if by > lead.map_or(0, |(_, most)| most) {
                lead = Some((change, by));
            }
        }
        if let Some((change, by)) = lead {
            let way = if change.before.is_some_and(|b| change.after > b) {
                "more"
            } else {
                "fewer"
            };
            let noun = if by == 1 { "row" } else { "rows" };
            return format!("{} {way} {noun} in {}", thousands(by), change.table);
        }
        match self.tables.iter().filter(|t| t.is_new()).count() {
            0 => "No row counts changed".to_string(),
            1 => "1 new table".to_string(),
            n => format!("{n} new tables"),
        }
    }

    /// The quiet line beside the title: the run it is compared with, then how the checks fared.
    #[must_use]
    pub fn note<Tz: chrono::TimeZone>(&self, now: &chrono::DateTime<Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        let made = match self.tables.len() {
            1 => "It made 1 table.".to_string(),
            n => format!("It made {n} tables."),
        };
        let since = match self.earlier {
            Earlier::Run(at) => since_words(at, now),
            Earlier::Unread => {
                "The run before could not be read, so there is nothing to compare.".to_string()
            }
            Earlier::OnlyFailed | Earlier::None => made,
        };
        match checks_words(self.checks) {
            Some(checks) => format!("{since} {checks}"),
            None => since,
        }
    }
}

/// Each table `view` counted, in the order the run's graph reads, sources first.
fn table_counts(view: &ContractView) -> impl Iterator<Item = (AssetId, u64)> + '_ {
    view.order.iter().filter_map(|id| {
        let asset = view.assets.get(id)?;
        let table = matches!(
            asset.contract_kind,
            ContractAssetKind::Table | ContractAssetKind::Model
        );
        // A table whose step this run left out for another reason than being current says
        // nothing of this run.
        (table && (asset.materialized || asset.in_place))
            .then_some(asset.row_count)
            .flatten()
            .map(|rows| (id.clone(), rows))
    })
}

/// `n` rows, singular at one.
fn rows_words(n: u64) -> String {
    if n == 1 {
        "1 row".to_string()
    } else {
        format!("{} rows", thousands(n))
    }
}

/// The run compared with, by its time of day today and by its day otherwise.
fn since_words<Tz: chrono::TimeZone>(
    at: Option<chrono::DateTime<chrono::FixedOffset>>,
    now: &chrono::DateTime<Tz>,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Datelike;
    let Some(at) = at else {
        return "since the run before.".to_string();
    };
    let at = at.with_timezone(&now.timezone());
    if at.date_naive() == now.date_naive() {
        format!("since the run at {}.", at.format("%H:%M"))
    } else if at.year() == now.year() {
        format!("since the run on {}.", at.format("%-d %B"))
    } else {
        format!("since the run on {}.", at.format("%-d %B %Y"))
    }
}

/// How the run's checks fared, or `None` for a run with no checks.
fn checks_words(checks: ChecksSummary) -> Option<String> {
    let total = checks.total();
    Some(match (total, checks.passed) {
        (0, _) => return None,
        (1, 1) => "Its check passed.".to_string(),
        (1, _) => "Its check did not pass.".to_string(),
        (total, passed) if total == passed => format!("All {total} checks passed."),
        (total, passed) => format!("{passed} of {total} checks passed."),
    })
}

/// What one frame of the sheet drew, in window coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct RunChangesDrawn {
    /// The sheet.
    pub rect: egui::Rect,
    /// The button that puts the sheet away.
    pub close: egui::Rect,
    /// Whether it was pressed.
    pub closed: bool,
}

/// Where the sheet's heading goes for a width: the title, the note, and the height they take.
struct Heading {
    title: std::sync::Arc<egui::Galley>,
    note: std::sync::Arc<egui::Galley>,
    /// How far under the sheet's top each starts.
    title_top: f32,
    note_top: f32,
    /// Whether the note stands on a line of its own under the title.
    below: bool,
    height: f32,
}

fn heading(ui: &egui::Ui, changes: &RunChanges, note: &str, room: f32, mode: Mode) -> Heading {
    let sem = semantic(mode.is_dark());
    // Two lines at most, so the smallest window shows the whole of an ordinary heading.
    let laid = |text: &str, font: egui::FontId, ink| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, ink, room.max(0.0));
        job.wrap.max_rows = 2;
        ui.painter().layout_job(job)
    };
    let title = laid(
        &changes.title(),
        chrome::screen_title_font(ui),
        chrome::colour(sem.text.primary),
    );
    let note = laid(
        note,
        egui::FontId::proportional(typography::UI_SIZE),
        chrome::colour(sem.text.muted),
    );
    let below = title.rows.len() > 1
        || note.rows.len() > 1
        || title.size().x + spacing::SPACE_4 + note.size().x > room;
    let band = chrome::header_band_height();
    // The first line stands where a one-line title does, and the rest hangs under it.
    let line = title.rows.first().map_or(0.0, |row| row.rect().height());
    let title_top = (band - line) / 2.0;
    let note_top = if below {
        (title_top + title.size().y + spacing::SPACE_1).max(band)
    } else {
        (band - note.size().y) / 2.0
    };
    let height = if below {
        note_top + note.size().y + spacing::SPACE_2
    } else {
        band
    };
    Heading {
        title,
        note,
        title_top,
        note_top,
        below,
        height,
    }
}

/// How tall the sheet is on a canvas `canvas` tall: `whole` where that fits, and otherwise what
/// its share of the canvas and the room the rows need leave it, its own rows scrolling. `None`
/// where that is under `least`, its heading and one row.
fn sheet_height(canvas: f32, whole: f32, least: f32, gap: f32) -> Option<f32> {
    let most = (canvas * MOST_OF_CANVAS)
        .max(least)
        .min(canvas - gap - LEAST_BELOW);
    (most >= least).then(|| whole.min(most))
}

/// The room the two columns of figures take at the right of every row.
#[derive(Clone, Copy, Debug)]
struct FigureColumns {
    difference: f32,
    counts: f32,
}

/// Columns as wide as the widest figure in them, so the bars line up and nothing covers them.
fn figure_columns(ui: &egui::Ui, changes: &RunChanges) -> FigureColumns {
    let widest = |least: f32, words: fn(&TableChange) -> String| {
        changes.tables.iter().fold(least, |widest, change| {
            let font = egui::FontId::proportional(typography::UI_SIZE);
            let galley =
                ui.painter()
                    .layout_no_wrap(words(change), font, egui::Color32::PLACEHOLDER);
            widest.max(galley.size().x + spacing::SPACE_4)
        })
    };
    FigureColumns {
        difference: widest(88.0, |change| change.difference(true)),
        counts: widest(168.0, TableChange::counts),
    }
}

/// Draw the sheet at the top of `canvas` and answer what it drew and the rectangle left for what
/// the canvas holds, a region's gap under the sheet. `None` where the canvas is too short for
/// both.
pub fn draw(
    ui: &mut egui::Ui,
    canvas: egui::Rect,
    changes: &RunChanges,
    note: &str,
    mode: Mode,
) -> Option<(RunChangesDrawn, egui::Rect)> {
    let sem = semantic(mode.is_dark());
    let inset = spacing::SPACE_6;
    // The button's room is held back before the heading is laid out, so neither covers it.
    let close_room = 72.0;
    let head = heading(
        ui,
        changes,
        note,
        canvas.width() - 2.0 * inset - close_room,
        mode,
    );
    #[allow(clippy::cast_precision_loss)]
    let list = changes.tables.len() as f32 * ROW_HEIGHT;
    let whole = head.height + list + spacing::SPACE_4;
    let gap = chrome::region_gap();
    let least = head.height + ROW_HEIGHT + spacing::SPACE_4;
    let height = sheet_height(canvas.height(), whole, least, gap)?;
    let sheet = egui::Rect::from_min_size(canvas.min, egui::vec2(canvas.width(), height));
    chrome::sheet(ui.painter(), sheet, mode);

    let band = egui::Rect::from_min_size(
        sheet.min,
        egui::vec2(sheet.width(), chrome::header_band_height()),
    );
    let title_at = egui::pos2(band.left() + inset, band.top() + head.title_top);
    let note_left = if head.below {
        title_at.x
    } else {
        title_at.x + head.title.size().x + spacing::SPACE_4
    };
    let note_at = egui::pos2(note_left, band.top() + head.note_top);
    let quiet = chrome::colour(sem.text.muted);
    ui.painter()
        .galley(title_at, head.title, chrome::colour(sem.text.primary));
    ui.painter().galley(note_at, head.note, quiet);

    let mut at_end = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("run-changes-close")
            .max_rect(band.shrink2(egui::vec2(spacing::SPACE_3, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let close = meridian_egui::button(
        &mut at_end,
        meridian_egui::Button::new(CLOSE_LABEL).weight(meridian_egui::Weight::Quiet),
    );
    let _ = meridian_egui::tooltip_for_action(close.response.clone(), CLOSE_HOVER, None);

    let body = egui::Rect::from_min_max(
        egui::pos2(sheet.left() + inset, sheet.top() + head.height),
        egui::pos2(sheet.right() - inset, sheet.bottom() - spacing::SPACE_2),
    );
    let mut rows = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("run-changes-rows")
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    rows.shrink_clip_rect(body);
    egui::ScrollArea::vertical()
        .id_salt("run-changes-scroll")
        .auto_shrink([false, false])
        .show(&mut rows, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let columns = figure_columns(ui, changes);
            for change in &changes.tables {
                let (row, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                    egui::Sense::hover(),
                );
                if draw_row(ui, row, change, changes.has_earlier(), columns, mode) {
                    let _ = response.on_hover_text(&change.table);
                }
            }
        });

    let rest =
        egui::Rect::from_min_max(egui::pos2(canvas.left(), sheet.bottom() + gap), canvas.max);
    Some((
        RunChangesDrawn {
            rect: sheet,
            close: close.response.rect,
            closed: close.clicked,
        },
        rest,
    ))
}

/// Draw one table's row, and answer whether its name was cut.
fn draw_row(
    ui: &egui::Ui,
    row: egui::Rect,
    change: &TableChange,
    earlier: bool,
    columns: FigureColumns,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    let strong = chrome::colour(sem.text.primary);
    let quiet = chrome::colour(sem.text.muted);
    // A table that has not moved steps back, so the ones that have are seen first.
    let stands_out = change.moved() || change.before.is_none();
    let ink = if stands_out { strong } else { quiet };
    let font = egui::FontId::proportional(typography::UI_SIZE);
    let painter = ui.painter();
    let centred =
        |x: f32, galley: &egui::Galley| egui::pos2(x, row.center().y - galley.size().y / 2.0);

    let mut right = row.right();
    if earlier {
        let difference = painter.layout_no_wrap(change.difference(true), font.clone(), ink);
        painter.galley(
            centred(right - difference.size().x, &difference),
            difference,
            ink,
        );
        right -= columns.difference;
    }
    let counts = painter.layout_no_wrap(change.counts(), font.clone(), ink);
    let counts_left = right - counts.size().x;
    painter.galley(centred(counts_left, &counts), counts, ink);

    // The bar has the same place on every row, so the lengths line up.
    let bar_left = row.left() + row.width() * 0.3;
    let bar_right = right - columns.counts;
    let bars = earlier && row.width() >= LEAST_WIDTH_FOR_BARS && bar_right > bar_left;
    let name_end = if bars { bar_left } else { counts_left };
    let mut job = egui::text::LayoutJob::simple_singleline(change.table.clone(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (name_end - spacing::SPACE_4 - row.left()).max(0.0),
    );
    let name = painter.layout_job(job);
    let cut = name.elided;
    painter.galley(centred(row.left(), &name), name, ink);

    if let (true, Some(before)) = (bars, change.before) {
        let track = egui::Rect::from_min_max(
            egui::pos2(bar_left, row.center().y - BAR_HEIGHT / 2.0),
            egui::pos2(bar_right, row.center().y + BAR_HEIGHT / 2.0),
        );
        let (kept, moved) = bar_parts(track, before, change.after);
        painter.rect_filled(kept, 0.0, chrome::colour(sem.borders.strong));
        if change.after > before {
            painter.rect_filled(moved, 0.0, strong);
        } else if change.after < before {
            // What has gone is an outline: the rows are not there to fill it.
            painter.rect_stroke(
                moved,
                0.0,
                egui::Stroke::new(1.0, quiet),
                egui::StrokeKind::Inside,
            );
        }
    }
    cut
}

/// The part of `track` for the rows both runs had, and the part for the rows gained or lost, the
/// larger of the two counts filling it. A change is at least [`LEAST_PART`] wide.
fn bar_parts(track: egui::Rect, before: u64, after: u64) -> (egui::Rect, egui::Rect) {
    let most = before.max(after);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let moved = if before == after {
        0.0
    } else {
        ((before.abs_diff(after) as f64 / most as f64) as f32 * track.width())
            .clamp(LEAST_PART.min(track.width()), track.width())
    };
    let edge = track.right() - moved;
    (
        egui::Rect::from_min_max(track.min, egui::pos2(edge, track.bottom())),
        egui::Rect::from_min_max(egui::pos2(edge, track.top()), track.max),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record of a run of `protocol`, with `tables` as `(name, rows, state)` one step each.
    fn record(id: &str, at: &str, outcome: &str, tables: &[(&str, u64, &str)]) -> ContractView {
        let assets: Vec<_> = tables
            .iter()
            .map(|(name, rows, _)| {
                serde_json::json!({
                    "id": format!("table:{name}"), "kind": "table", "name": name,
                    "row_count": rows, "produced_by": format!("make_{name}"),
                })
            })
            .collect();
        let steps: Vec<_> = tables
            .iter()
            .map(|(name, _, state)| {
                serde_json::json!({
                    "name": format!("make_{name}"), "kind": "sql",
                    "status": {"state": state},
                })
            })
            .collect();
        let mut json: serde_json::Value = serde_json::from_str(include_str!(
            "../../brightfield-protocol/fixtures/hashed_run.contract.json"
        ))
        .expect("the fixture parses");
        json["run"]["run_id"] = id.into();
        json["run"]["finished_at"] = at.into();
        json["run"]["outcome"] = outcome.into();
        json["assets"] = assets.into();
        json["steps"] = steps.into();
        let contract: brightfield_protocol::Contract =
            serde_json::from_value(json).expect("a contract");
        brightfield_protocol::contract_graph::build_contract_view(&contract)
    }

    fn between(latest: &ContractView, earlier: Vec<ContractView>) -> RunChanges {
        RunChanges::between(Path::new("/p"), latest, earlier.into_iter().map(Some))
            .expect("changes")
    }

    fn now() -> chrono::DateTime<chrono::FixedOffset> {
        chrono::DateTime::parse_from_rfc3339("2026-12-30T12:00:00Z").expect("a time")
    }

    const OK: &str = "success";

    #[test]
    fn counts_come_from_the_newest_earlier_run_that_finished_well() {
        let latest = record("4", "2026-12-30T11:59:00Z", OK, &[("quakes", 14_132, OK)]);
        let changes = between(
            &latest,
            vec![
                record("3", "2026-12-20T09:00:00Z", "error", &[("quakes", 3, OK)]),
                record("2", "2026-12-01T09:00:00Z", OK, &[("quakes", 12_927, OK)]),
                record("1", "2026-11-01T09:00:00Z", OK, &[("quakes", 1, OK)]),
            ],
        );
        assert_eq!(changes.tables[0].counts(), "12,927 to 14,132");
        assert_eq!(changes.tables[0].difference(true), "+1,205");
        assert_eq!(changes.title(), "1,205 more rows in quakes");
        assert_eq!(changes.note(&now()), "since the run on 1 December.");
    }

    #[test]
    fn with_no_run_before_it_says_so_and_gives_the_counts_alone() {
        let latest = record("1", "2026-12-30T11:59:00Z", OK, &[("quakes", 99, OK)]);
        let first = between(&latest, Vec::new());
        assert_eq!(first.title(), "First run");
        assert_eq!(first.note(&now()), "It made 1 table.");
        assert_eq!(first.tables[0].counts(), "99 rows");
        assert_eq!(first.tables[0].difference(false), "");

        let failed = record("0", "2026-12-29T09:00:00Z", "error", &[("quakes", 5, OK)]);
        let after_a_failure = between(&latest, vec![failed]);
        assert_eq!(after_a_failure.title(), "First run to finish");
        assert_eq!(after_a_failure.tables[0].before, None);
    }

    #[test]
    fn a_table_that_shrank_leads_when_its_change_is_the_largest() {
        let latest = record(
            "2",
            "2026-12-30T11:59:00Z",
            OK,
            &[("kept", 10, OK), ("lost", 58, OK), ("grew", 11, OK)],
        );
        let changes = between(
            &latest,
            vec![record(
                "1",
                "2026-12-30T09:05:00Z",
                OK,
                &[("kept", 10, OK), ("lost", 100, OK), ("grew", 10, OK)],
            )],
        );
        assert_eq!(changes.title(), "42 fewer rows in lost");
        assert_eq!(changes.note(&now()), "since the run at 09:05.");
        let said: BTreeMap<_, _> = changes
            .tables
            .iter()
            .map(|t| (t.table.as_str(), t.difference(true)))
            .collect();
        assert_eq!(said["kept"], "same count");
        assert_eq!(said["lost"], "\u{2212}42");
        assert_eq!(said["grew"], "+1");
        let order: Vec<_> = changes.tables.iter().map(|t| t.table.as_str()).collect();
        assert_eq!(
            order,
            ["lost", "grew", "kept"],
            "the largest change is not first"
        );
    }

    #[test]
    fn a_table_the_run_before_did_not_count_is_new_and_equal_counts_say_so() {
        let before = || record("1", "2025-12-30T09:00:00Z", OK, &[("a", 10, OK)]);
        let same = record("2", "2026-12-30T11:59:00Z", OK, &[("a", 10, OK)]);
        let changes = between(&same, vec![before()]);
        assert_eq!(changes.title(), "No row counts changed");
        assert_eq!(changes.note(&now()), "since the run on 30 December 2025.");

        let more = record(
            "3",
            "2026-12-30T11:59:00Z",
            OK,
            &[("a", 10, OK), ("b", 4, OK)],
        );
        let changes = between(&more, vec![before()]);
        assert_eq!(changes.title(), "1 new table");
        let b = changes.tables.iter().find(|t| t.table == "b").expect("b");
        assert_eq!(
            (b.counts(), b.difference(true)),
            ("4 rows".into(), "new table".into())
        );
    }

    #[test]
    fn a_table_the_run_before_left_out_is_not_called_new() {
        let run = |id, at, state| record(id, at, OK, &[("quakes", 9, OK), ("weeks", 4, state)]);
        let changes = between(
            &run("3", "2026-12-30T10:00:00Z", OK),
            vec![
                run("2", "2026-12-30T09:00:00Z", "skipped"),
                run("1", "2026-12-30T08:00:00Z", OK),
            ],
        );
        let weeks = changes.tables.iter().find(|t| t.table == "weeks");
        assert_eq!(
            weeks.expect("the table is listed").difference(true),
            "no earlier count"
        );
        assert_eq!(changes.title(), "No row counts changed");
    }

    #[test]
    fn a_failed_run_and_a_table_left_out_of_the_run_say_nothing() {
        let failed = record("2", "2026-12-30T11:59:00Z", "error", &[("a", 10, OK)]);
        assert_eq!(
            RunChanges::between(Path::new("/p"), &failed, Vec::new()),
            None
        );
        // Skipped with no reason that proves its table current.
        let left_out = record("2", "2026-12-30T11:59:00Z", OK, &[("a", 10, "skipped")]);
        assert_eq!(
            RunChanges::between(Path::new("/p"), &left_out, Vec::new()),
            None
        );
    }

    /// A record that cannot be read is not passed over for an older one, nor taken for no run.
    #[test]
    fn a_run_before_that_cannot_be_read_is_said() {
        let latest = record("3", "2026-12-30T11:59:00Z", OK, &[("a", 10, OK)]);
        let oldest = record("1", "2026-12-28T11:59:00Z", OK, &[("a", 4, OK)]);
        let changes =
            RunChanges::between(Path::new("/p"), &latest, [None, Some(oldest)]).expect("changes");
        assert_eq!(changes.earlier, Earlier::Unread);
        assert_eq!(changes.title(), "The run finished");
        assert!(changes
            .note(&now())
            .starts_with("The run before could not be read"));
    }

    #[test]
    fn the_checks_are_counted_in_words() {
        let checks = |passed, warned| {
            checks_words(ChecksSummary {
                passed,
                warned,
                failed: 0,
            })
        };
        assert_eq!(checks(0, 0), None);
        assert_eq!(checks(1, 0).as_deref(), Some("Its check passed."));
        assert_eq!(checks(0, 1).as_deref(), Some("Its check did not pass."));
        assert_eq!(checks(3, 0).as_deref(), Some("All 3 checks passed."));
        assert_eq!(checks(2, 1).as_deref(), Some("2 of 3 checks passed."));
    }

    #[test]
    fn a_small_change_in_a_large_table_still_shows_on_its_bar() {
        let track = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 10.0));
        let (kept, moved) = bar_parts(track, 1_000_000, 1_000_001);
        assert!((moved.width() - LEAST_PART).abs() < 0.01);
        assert!((kept.width() + moved.width() - 400.0).abs() < 0.01);
        assert_eq!(bar_parts(track, 5, 5).1.width(), 0.0);
        assert_eq!(bar_parts(track, 0, 5).0.width(), 0.0);
        assert!((bar_parts(track, 100, 75).1.width() - 100.0).abs() < 0.01);
    }

    /// Lay `add` out in a window with the app's own fonts.
    fn with_ui<T>(mut add: impl FnMut(&mut egui::Ui) -> T) -> T {
        let ctx = egui::Context::default();
        crate::design::install_fonts(&ctx);
        let mut out = None;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| out = Some(add(ui)));
        out.expect("a frame ran")
    }

    #[test]
    fn a_title_on_two_lines_keeps_clear_of_the_rows() {
        let table = "earthquakes_with_their_nearest_city_and_country";
        let changes = between(
            &record("b", "2026-12-30T10:00:00Z", OK, &[(table, 125, OK)]),
            vec![record("a", "2026-12-30T09:00:00Z", OK, &[(table, 100, OK)])],
        );
        let mut wrapped = 0;
        with_ui(|ui| {
            for room in (300..700_u16).step_by(4) {
                let head = heading(ui, &changes, "today.", room.into(), Mode::Light);
                wrapped += usize::from(head.title.rows.len() > 1);
                let under_title = head.title_top + head.title.size().y;
                assert!(
                    under_title <= head.height,
                    "at {room} the title runs to {under_title}, into rows that start at {}",
                    head.height
                );
            }
        });
        assert!(wrapped > 0, "no width put the title on two lines");
    }

    #[test]
    fn a_short_canvas_shortens_the_sheet_before_it_drops_it() {
        // The smallest window with the console and the ribbon open.
        let height = sheet_height(340.0, 190.0, 72.0, 6.0).expect("a sheet");
        assert!(height >= 72.0 && 340.0 - height - 6.0 >= LEAST_BELOW);
        assert_eq!(sheet_height(900.0, 190.0, 72.0, 6.0), Some(190.0));
        assert_eq!(sheet_height(270.0, 190.0, 72.0, 6.0), None);
    }

    #[test]
    fn figures_in_the_billions_keep_to_their_columns() {
        let changes = between(
            &record("b", "2026-12-30T10:00:00Z", OK, &[("t", 7_100_000_000, OK)]),
            vec![record(
                "a",
                "2026-12-30T09:00:00Z",
                OK,
                &[("t", 5_000_000_000, OK)],
            )],
        );
        with_ui(|ui| {
            let columns = figure_columns(ui, &changes);
            let wide = |text: String| {
                let font = egui::FontId::proportional(typography::UI_SIZE);
                let ink = egui::Color32::BLACK;
                ui.painter().layout_no_wrap(text, font, ink).size().x
            };
            let change = &changes.tables[0];
            assert!(wide(change.difference(true)) < columns.difference);
            assert!(wide(change.counts()) < columns.counts);
        });
    }
}
