//! The Share menu's sections: what it offers for what is selected.
//!
//! The Share button beside Run opens a menu with two sections: the selected
//! node's, and the Protocol's. A chart hands over its picture, a table its
//! rows, and the Protocol itself always comes last. Each row is a registered
//! verb, so the menu offers nothing the palette, the ribbon and the keys do not
//! reach too; the window reads each row's label, key and unavailable sentence
//! through [`crate::ribbon::ribbon_views`], as the ribbon does.

use brightfield_keys::ribbon::RibbonEntry;
use brightfield_keys::{Need, Selected, Situation};

/// The `share` verb's longname: it opens the Share menu below the Share button.
pub const SHARE: &str = "share";

/// What the picture rows say on the panel grid, where no tile is open.
pub const OPEN_A_TILE: &str = "Open a tile to share its picture.";

/// What the Share button says, and the name it is read by.
pub const SHARE_LABEL: &str = "Share";

/// One section of the Share menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareSection {
    /// The chart's picture, copied or saved.
    Picture,
    /// The table's rows, saved as an Excel workbook or a CSV.
    Rows,
    /// The Protocol, saved as an archive that runs on arrival.
    Protocol,
}

/// The sections the menu shows for `situation`, the selected node's first:
/// a chart gives its picture, table rows give their rows, and anything else
/// gives the Protocol alone.
///
/// A chart counts where the window says in its own words what a chart needs
/// ([`Situation::instead`]): the panel grid shows the picture rows greyed with
/// the sentence that says to open a tile, rather than leaving them out.
#[must_use]
pub fn sections(situation: &Situation) -> Vec<ShareSection> {
    let chart = Need::Selected(Selected::Chart);
    let node = if situation.meets(chart) || situation.instead.iter().any(|(need, _)| *need == chart)
    {
        Some(ShareSection::Picture)
    } else if situation.meets(Need::Selected(Selected::NodeRows)) {
        Some(ShareSection::Rows)
    } else {
        None
    };
    node.into_iter()
        .chain(std::iter::once(ShareSection::Protocol))
        .collect()
}

/// The verbs `section` lists, in order. The early-access row ends each section.
#[must_use]
pub const fn rows(section: ShareSection) -> &'static [&'static str] {
    match section {
        ShareSection::Picture => &[
            "copy-chart-picture",
            "export-chart-picture",
            "early-access-publish",
        ],
        ShareSection::Rows => &["save-rows-excel", "save-rows-csv", "early-access-schedule"],
        ShareSection::Protocol => &["share-protocol", "early-access-collaborate"],
    }
}

/// `sections`' rows as the groups [`crate::ribbon::ribbon_views`] reads.
#[must_use]
pub fn groups(sections: &[ShareSection]) -> Vec<Vec<RibbonEntry>> {
    sections
        .iter()
        .map(|&section| {
            rows(section)
                .iter()
                .map(|&longname| RibbonEntry { longname, icon: "" })
                .collect()
        })
        .collect()
}

/// How a row reads in the menu, from the command's own `label`: a row that
/// writes a file names the file's format, a row that opens a dialog or the
/// save panel ends in an ellipsis, and a row that opens the early-access page
/// in the browser ends in ↗.
///
/// The format is the menu's alone: the palette and the ribbon keep the
/// command's own label, which is what the palette's search reads and ranks.
#[must_use]
pub fn menu_label(longname: &str, label: &str) -> String {
    if crate::share_door::Want::from_verb(longname).is_some() {
        format!("{label} \u{2197}")
    } else if let Some(named) = file_label(longname) {
        format!("{named}\u{2026}")
    } else {
        label.to_owned()
    }
}

/// The menu's own words for a row that writes a file, naming the format it
/// writes, or `None` for another row, such as Copy chart as picture, as
/// `file_rows_name_their_format` holds.
#[must_use]
pub const fn file_label(longname: &str) -> Option<&'static str> {
    Some(match longname.as_bytes() {
        b"export-chart-picture" => "Export chart as PNG",
        b"save-rows-excel" => "Save rows as Excel (.xlsx)",
        b"save-rows-csv" => "Save rows as CSV (.csv)",
        b"share-protocol" => "Save a copy (.zip)",
        _ => return None,
    })
}

/// The open Share menu: where its cursor is among all its rows, top to bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShareMenu {
    /// The row the keys act on, counted across the sections.
    pub cursor: usize,
    /// Whether the keys have moved the cursor since the menu opened.
    pub walked: bool,
}

impl ShareMenu {
    /// Move the cursor one row down, or up when `up`, wrapping round `count`
    /// rows.
    pub fn step(&mut self, up: bool, count: usize) {
        self.walked = true;
        if count == 0 {
            self.cursor = 0;
            return;
        }
        let at = self.cursor.min(count - 1);
        self.cursor = if up {
            (at + count - 1) % count
        } else {
            (at + 1) % count
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holding(selected: &[Selected]) -> Situation {
        Situation {
            selected: selected.to_vec(),
            ..Situation::default()
        }
    }

    #[test]
    fn a_chart_shares_its_picture_and_the_protocol() {
        // A chart over a table also has the table's rows in focus; the picture
        // is what it shares.
        let situation = holding(&[Selected::Protocol, Selected::Chart, Selected::NodeRows]);
        assert_eq!(
            sections(&situation),
            vec![ShareSection::Picture, ShareSection::Protocol]
        );
    }

    #[test]
    fn a_table_shares_its_rows_and_the_protocol() {
        let situation = holding(&[Selected::Protocol, Selected::Rows, Selected::NodeRows]);
        assert_eq!(
            sections(&situation),
            vec![ShareSection::Rows, ShareSection::Protocol]
        );
    }

    #[test]
    fn the_graph_shares_only_the_protocol() {
        let situation = holding(&[Selected::Protocol, Selected::Graph]);
        assert_eq!(sections(&situation), vec![ShareSection::Protocol]);
    }

    #[test]
    fn the_panel_grid_keeps_the_picture_section_for_its_sentence() {
        let mut situation = holding(&[Selected::Protocol]);
        situation.instead.push((
            Need::Selected(Selected::Chart),
            "Open a tile to share its picture.".to_owned(),
        ));
        assert_eq!(
            sections(&situation),
            vec![ShareSection::Picture, ShareSection::Protocol]
        );
    }

    #[test]
    fn every_row_is_a_registered_verb() {
        let registry = brightfield_keys::registry();
        for section in [
            ShareSection::Picture,
            ShareSection::Rows,
            ShareSection::Protocol,
        ] {
            for longname in rows(section) {
                assert!(
                    registry.iter().any(|v| v.longname == *longname),
                    "{longname} is not registered"
                );
            }
        }
        assert!(registry.iter().any(|v| v.longname == SHARE));
    }

    #[test]
    fn paid_rows_end_in_an_arrow_and_dialog_rows_in_an_ellipsis() {
        assert_eq!(
            menu_label("early-access-collaborate", "Hosted protocols"),
            "Hosted protocols \u{2197}"
        );
        assert_eq!(
            menu_label("share-protocol", "Save a copy to share"),
            "Save a copy (.zip)\u{2026}"
        );
        assert_eq!(
            menu_label("copy-chart-picture", "Copy chart as picture"),
            "Copy chart as picture"
        );
    }

    #[test]
    fn file_rows_name_their_format() {
        let registry = brightfield_keys::registry();
        let label = |longname: &str| {
            let verb = registry
                .iter()
                .find(|v| v.longname == longname)
                .expect("registered");
            menu_label(longname, verb.label)
        };
        assert_eq!(label("export-chart-picture"), "Export chart as PNG\u{2026}");
        assert_eq!(
            label("save-rows-excel"),
            "Save rows as Excel (.xlsx)\u{2026}"
        );
        assert_eq!(label("save-rows-csv"), "Save rows as CSV (.csv)\u{2026}");
        assert_eq!(label("share-protocol"), "Save a copy (.zip)\u{2026}");
        // The early-access rows keep their own words and carry no price.
        assert_eq!(label("early-access-publish"), "Keep it published \u{2197}");
        assert_eq!(
            label("early-access-schedule"),
            "Send it on a schedule \u{2197}"
        );
        assert_eq!(
            label("early-access-collaborate"),
            "Hosted protocols \u{2197}"
        );
        // The copy row writes no file, so it names no format.
        assert_eq!(label("copy-chart-picture"), "Copy chart as picture");
    }

    #[test]
    fn the_cursor_wraps_round_the_rows() {
        let mut menu = ShareMenu::default();
        menu.step(true, 5);
        assert_eq!(menu.cursor, 4);
        menu.step(false, 5);
        assert_eq!(menu.cursor, 0);
        menu.step(false, 0);
        assert_eq!(menu.cursor, 0);
    }
}
