//! What a dashboard's pane says around its page: the claim at its head, in its author's words, and
//! the foot that invites a drag.

use brightfield_model::panel_capture::DASHBOARDS_DIR;
use brightfield_protocol::graph::AssetKind;
use brightfield_spec::analysis::BrushKind;
use brightfield_spec::ast::{
    selections_holding, Component, MarkData, PlotNode, Spec, ValueOrParamRef,
};
use brightfield_spec::layout::collect_plot_nodes;
use brightfield_workbench::chrome;
use brightfield_workbench::subject::Claim;
use meridian_design::{semantic, spacing};

use crate::app::ChartDoc;
use crate::design::Mode;
use crate::grid_foot::FOOT_BAND_HEIGHT;
use crate::pipeline::PlotHandle;
use crate::protocol::ui_font;

use super::{CanvasHolds, MeridianApp};

/// The least height a pane's body keeps over the foot. A shorter one draws no foot.
const LEAST_BODY: f32 = 160.0;

/// The invitation a dashboard's foot drew.
#[derive(Clone, Debug, PartialEq)]
pub struct InviteDrawn {
    /// What it said.
    pub words: &'static str,
    /// The band it stood in.
    pub band: egui::Rect,
}

/// `text` on one line, or `None` when it is blank.
fn one_line(text: Option<&str>) -> Option<String> {
    let line = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// `text`'s letters and digits in lower case, so names compare however they are spaced or cased.
fn bare(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `title` without the file's extension it ends with. Only one short word after the last dot is an
/// extension: more than that is a sentence.
fn stem_of(title: &str) -> &str {
    title
        .rsplit_once('.')
        .filter(|(_, end)| (1..=10).contains(&end.len()))
        .filter(|(_, end)| end.chars().all(|c| c.is_ascii_alphanumeric()))
        .map_or(title, |(stem, _)| stem)
}

/// The claim `title` and `description` make for a document called `names`.
///
/// A dashboard Brightfield generated is titled with its file's name, which is a name and no claim:
/// a title that is one of `names`, however its words are spaced or cased and with or without a
/// file's extension, or that is the file one of them was made from, leaves the header as it is for
/// any other node. A line with no title stands under the document's own name, the first of
/// `names`.
fn claim_of(title: Option<&str>, description: Option<&str>, names: &[&str]) -> Option<Claim> {
    let line = one_line(description);
    let is_name = |title: &str| {
        let stem = stem_of(title);
        // A table's name is compared whole: its `_` may stand for a letter of another script.
        let table = crate::one_step::stem_name(stem);
        let own = [bare(title), bare(stem)];
        names
            .iter()
            .any(|name| own.contains(&bare(name)) || table.eq_ignore_ascii_case(name))
    };
    let title = one_line(title.filter(|title| !is_name(title.trim())));
    let title = match title {
        Some(title) => title,
        None => {
            line.as_ref()?;
            (*names.first()?).to_string()
        }
    };
    Some(Claim { title, line })
}

/// The selections the marks of `plot` are filtered by.
fn filtered_by(plot: &PlotNode) -> impl Iterator<Item = &str> {
    plot.items.iter().filter_map(|item| {
        let Component::Mark(mark) = item else {
            return None;
        };
        let on_data = match &mark.data {
            Some(MarkData::From { filter_by, .. }) => filter_by.as_ref(),
            _ => None,
        };
        on_data
            .or_else(|| match mark.options.get("filterBy") {
                Some(ValueOrParamRef::Param(param)) => Some(param),
                _ => None,
            })
            .map(|param| param.0.as_str())
    })
}

/// What the foot of a page of `plots` says, or `None` where a drag on one chart filters no other.
///
/// It is read off what the page declares, so the foot never invites a drag that does nothing: a
/// chart counts when a drag on it writes a selection some other chart on the page is filtered by.
fn invitation(spec: &Spec, plots: &[PlotHandle]) -> Option<&'static str> {
    let nodes = collect_plot_nodes(spec);
    let page: Vec<(&PlotHandle, Vec<&str>)> = plots
        .iter()
        .filter(|plot| plot.is_drawn())
        .map(|plot| {
            let filters = nodes
                .iter()
                .find(|(path, _)| *path == plot.path)
                .map_or_else(Vec::new, |(_, node)| filtered_by(node).collect());
            (plot, filters)
        })
        .collect();
    // A selection takes in the ones it includes, so a chart filtered by it follows them too.
    let holds = |filter: &str, written: &str| {
        selections_holding(&spec.params, written)
            .iter()
            .any(|name| name == filter)
    };
    let mut dragged = 0;
    let mut all_follow = true;
    for (i, (plot, _)) in page.iter().enumerate() {
        let written: Vec<&str> = plot
            .gestures
            .iter()
            .filter(|gesture| {
                matches!(
                    gesture.kind,
                    BrushKind::IntervalX
                        | BrushKind::IntervalY
                        | BrushKind::IntervalXY
                        | BrushKind::Region
                )
            })
            .map(|gesture| gesture.selection.as_str())
            .collect();
        let others = page.iter().enumerate().filter(|(j, _)| *j != i);
        let followers = others
            .clone()
            .filter(|(_, (_, filters))| filters.iter().any(|f| written.iter().any(|w| holds(f, w))))
            .count();
        if followers > 0 {
            dragged += 1;
            all_follow &= followers == others.count();
        }
    }
    match (dragged, dragged == page.len(), all_follow) {
        (0, ..) => None,
        (_, true, true) => Some("Drag across any chart to filter. Everything else follows."),
        (_, true, false) => Some("Drag across any chart to filter the charts linked to it."),
        (_, false, true) => Some("Drag across a chart to filter. Everything else follows."),
        (_, false, false) => Some("Drag across a chart to filter the charts linked to it."),
    }
}

/// What the foot of `pane` says over `doc`, or `None` where the page has no invitation to give or
/// the pane is too short to give up the band.
pub(super) fn foot_words(pane: egui::Rect, doc: &ChartDoc) -> Option<&'static str> {
    if pane.height() < LEAST_BODY + FOOT_BAND_HEIGHT {
        return None;
    }
    invitation(doc.live_dashboard()?.spec(), &doc.composed.plots)
}

/// Take the foot off the bottom of `pane` and draw the page's invitation in it, handing back what
/// is left for the pane. The pane keeps the whole of `pane` where the page has none to give.
pub(super) fn carve_foot(
    ui: &egui::Ui,
    pane: egui::Rect,
    doc: &ChartDoc,
    mode: Mode,
) -> (egui::Rect, Option<InviteDrawn>) {
    let Some(words) = foot_words(pane, doc) else {
        return (pane, None);
    };
    let top = pane.bottom() - FOOT_BAND_HEIGHT;
    let band = egui::Rect::from_min_max(egui::pos2(pane.left(), top), pane.max);
    let sem = semantic(mode.is_dark());
    ui.painter().line_segment(
        [band.left_top(), band.right_top()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.divider)),
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        words.to_owned(),
        ui_font(),
        chrome::colour(sem.text.secondary),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        2.0f32.mul_add(-spacing::PANEL_PADDING, band.width()),
    );
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(
            band.left() + spacing::PANEL_PADDING,
            band.center().y - galley.size().y / 2.0,
        ),
        galley,
        chrome::colour(sem.text.secondary),
    );
    (
        egui::Rect::from_min_max(pane.min, egui::pos2(pane.right(), top)),
        Some(InviteDrawn { words, band }),
    )
}

/// Whether `doc` is the dashboard generated behind an opened table, with no file of its own in a
/// `dashboards/` folder for its author to have written in.
fn unwritten(doc: &ChartDoc) -> bool {
    let saved = doc.spec_path.as_deref().is_some_and(|path| {
        path.ancestors().skip(1).any(|folder| {
            folder
                .file_name()
                .is_some_and(|name| name == DASHBOARDS_DIR)
        })
    });
    doc.supports_plot_placements() && !saved
}

impl MeridianApp {
    /// Whether the open Protocol's page is a dashboard titled with a claim, on the dashboard itself
    /// or on a table opened from it, whose rows the same page still answers.
    pub(super) fn page_leads_with_a_claim(&self) -> bool {
        let doc = &self.charts.doc;
        match &self.canvas_holds {
            CanvasHolds::Dashboard { .. } => self.claim_for(&self.canvas_holds).is_some(),
            CanvasHolds::View { node, .. } if doc.composed.plots.len() > 1 && !unwritten(doc) => {
                let mut names = vec![self.protocol.doc.model.node_label(node)];
                names.extend(
                    doc.spec_path
                        .as_deref()
                        .and_then(std::path::Path::file_stem)
                        .and_then(|stem| stem.to_str()),
                );
                claim_of(doc.composed.title.as_deref(), None, &names).is_some()
            }
            _ => false,
        }
    }

    /// The claim the pane holding `holds` leads with: a dashboard's own title and description, or
    /// those of a page of several charts opened from the Gallery. A chart's title is its own screen's to draw, and a
    /// dashboard generated behind a table has nothing its author wrote.
    pub(super) fn claim_for(&self, holds: &CanvasHolds) -> Option<Claim> {
        let doc = &self.charts.doc;
        let model = &self.protocol.doc.model;
        let mut names: Vec<&str> = Vec::new();
        match holds {
            CanvasHolds::Dashboard { node, table } => {
                if model.kind_of(node) != Some(AssetKind::Dashboard) {
                    return None;
                }
                names.push(model.node_label(node));
                names.push(model.node_label(table));
            }
            CanvasHolds::Chart if doc.composed.plots.len() > 1 => {}
            _ => return None,
        }
        if unwritten(doc) {
            return None;
        }
        let own = doc
            .spec_path
            .as_deref()
            .and_then(std::path::Path::file_stem)
            .and_then(|stem| stem.to_str());
        names.extend(own);
        claim_of(
            doc.composed.title.as_deref(),
            doc.composed.description.as_deref(),
            &names,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_is_the_authors_words_on_one_line_each() {
        let claim = claim_of(
            Some("Nine in ten struck near Fiji"),
            Some("2024,\n  magnitude 4 and over.\n"),
            &["overview"],
        )
        .expect("a claim");
        assert_eq!(claim.title, "Nine in ten struck near Fiji");
        assert_eq!(claim.line.as_deref(), Some("2024, magnitude 4 and over."));
    }

    #[test]
    fn a_title_that_names_the_file_is_no_claim() {
        for title in ["big_quakes", "big_quakes.csv", "Big Quakes.csv", "", "  "] {
            let claim = claim_of(Some(title), None, &["big_quakes"]);
            assert_eq!(claim, None, "{title:?}");
        }
        // The table of a file whose name needs more than its punctuation changed.
        for (title, table) in [
            ("2026 readings-final.csv", "t_2026_readings_final"),
            ("2026  readings.csv", "t_2026__readings"),
            ("Caf\u{e9}.csv", "caf_"),
            ("\u{6771}\u{4eac}.csv", "__"),
        ] {
            assert_eq!(claim_of(Some(title), None, &[table]), None, "{title:?}");
        }
    }

    /// A table's name holds `_` for each letter outside ASCII, which must not hide a title's own.
    #[test]
    fn a_title_in_any_script_is_a_claim() {
        for (title, table) in [
            ("\u{65e5}\u{672c}\u{306e}GDP", "gdp"),
            ("\u{c9}t\u{e9} 2024", "t_2024"),
            ("\u{65e5}\u{672c}\u{306e}\u{5730}\u{9707}", "__"),
        ] {
            let claim = claim_of(Some(title), None, &[table]);
            assert_eq!(claim.map(|claim| claim.title).as_deref(), Some(title));
        }
    }

    #[test]
    fn a_sentence_that_starts_with_the_files_name_is_a_claim() {
        for title in ["Orders. Where they come from", "Returns/Orders"] {
            let claim = claim_of(Some(title), None, &["orders"]).expect("a claim");
            assert_eq!(claim.title, title);
        }
    }

    #[test]
    fn a_line_with_no_claim_stands_under_the_documents_name() {
        let claim = claim_of(None, Some("2024 only."), &["overview", "quakes"]).expect("a claim");
        assert_eq!(claim.title, "overview");
        assert_eq!(claim.line.as_deref(), Some("2024 only."));
    }
}
