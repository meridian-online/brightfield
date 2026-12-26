//! The channels a chart's shelf names and the extents of the band that holds
//! one cell for each.
//!
//! A shelf cell says which column a channel of the chart's mark takes. The
//! chart kind's own slots do not decide the cells: the generated map's roles
//! are `lon` and `lat`, and the dot plot it becomes when x takes a column that
//! is not a coordinate has the same four channels, so the band reads the same
//! over both. The four are the mark, x, y and colour ([`ShelfChannel::STANDING`]).
//!
//! A label and a size are each read by one kind of mark, so their cells are on
//! the band only while the mark is of that kind: a `text` mark has a label cell
//! and a `dot` a size cell, after the four.
//!
//! Channel names carry no hue of their own: colour in Brightfield names a
//! column's kind, so each shelf cell shows its bound column's mark instead, and
//! active/open chrome uses the design system's focus tokens.
//!
//! # The band's extents
//!
//! [`BAND_HEIGHT`] and [`MARK_CELL_WIDTH`] are the band's own numbers, and
//! [`cell_widths`] is the split of a band's width into its cells. The split
//! reads the width and how many cells there are, so a cell keeps its width when
//! the column it names changes. No egui type appears in this file.

/// One channel of a chart's shelf, in the order the band draws them, left to
/// right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShelfChannel {
    /// The mark: dot, line, bar.
    Mark,
    /// The x axis.
    X,
    /// The y axis.
    Y,
    /// The colour of the marks, which a spec writes as `fill`.
    Colour,
    /// What a `text` mark prints, which a spec writes as `text`.
    Label,
    /// The size of a `dot`, which a spec writes as `r`.
    Size,
}

impl ShelfChannel {
    /// The four channels every chart's band has a cell for, in the order it
    /// draws them. A label's or a size's cell stands after them.
    pub const STANDING: [ShelfChannel; 4] = [
        ShelfChannel::Mark,
        ShelfChannel::X,
        ShelfChannel::Y,
        ShelfChannel::Colour,
    ];

    /// Every channel a band can have a cell for.
    pub const ALL: [ShelfChannel; 6] = [
        ShelfChannel::Mark,
        ShelfChannel::X,
        ShelfChannel::Y,
        ShelfChannel::Colour,
        ShelfChannel::Label,
        ShelfChannel::Size,
    ];

    /// Where the channel's cell stands in the band, counted from the left. No
    /// mark takes both a label and a size, so the two stand in one place.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            ShelfChannel::Mark => 0,
            ShelfChannel::X => 1,
            ShelfChannel::Y => 2,
            ShelfChannel::Colour => 3,
            ShelfChannel::Label | ShelfChannel::Size => 4,
        }
    }

    /// The word an analyst calls the channel, which is not the word the file
    /// writes: the file says `fill` where the shelf says `colour`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            ShelfChannel::Mark => "mark",
            ShelfChannel::X => "x axis",
            ShelfChannel::Y => "y axis",
            ShelfChannel::Colour => "colour",
            ShelfChannel::Label => "label",
            ShelfChannel::Size => "size",
        }
    }
}

/// The band's height in logical points, the same at every width.
pub const BAND_HEIGHT: f32 = 44.0;

/// The mark's cell, in logical points. The others share the rest of the band
/// equally.
pub const MARK_CELL_WIDTH: f32 = 88.0;

/// A label's or a size's cell while nothing is on it and its list is closed, in
/// logical points: room for its key and its word.
pub const EMPTY_CELL_WIDTH: f32 = 74.0;

/// The widths of a band's `cells` cells, the mark's first, at a band
/// `band_width` wide.
///
/// The mark's cell takes [`MARK_CELL_WIDTH`] and the others take equal shares
/// of what is left, so they sum to the band's width. With `last_small` the last
/// takes [`EMPTY_CELL_WIDTH`], or its share where that is less, and the rest
/// share what it gives up. A band narrower than the mark's cell gives that cell
/// the whole band and the others none.
#[must_use]
pub fn cell_widths(band_width: f32, cells: usize, last_small: bool) -> Vec<f32> {
    let mark = MARK_CELL_WIDTH.min(band_width.max(0.0));
    let others = cells.saturating_sub(1);
    let left = (band_width - mark).max(0.0);
    #[allow(clippy::cast_precision_loss)]
    let share = |of: f32, among: usize| of / among.max(1) as f32;
    let mut widths = vec![mark; cells.min(1)];
    if last_small && others > 1 {
        let small = EMPTY_CELL_WIDTH.min(share(left, others));
        widths.extend(std::iter::repeat_n(
            share(left - small, others - 1),
            others - 1,
        ));
        widths.push(small);
    } else {
        widths.extend(std::iter::repeat_n(share(left, others), others));
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_sum_to_the_band_and_the_mark_takes_its_own_width() {
        let w = cell_widths(578.0, 4, false);
        assert!((w[0] - 88.0).abs() < 1e-4, "{w:?}");
        for share in &w[1..] {
            assert!((share - 163.333_33).abs() < 1e-3, "{w:?}");
        }
        assert!((w.iter().sum::<f32>() - 578.0).abs() < 1e-3, "{w:?}");

        let five = cell_widths(578.0, 5, false);
        assert_eq!(five.len(), 5);
        assert!((five[0] - 88.0).abs() < 1e-4, "{five:?}");
        assert!((five[4] - 122.5).abs() < 1e-3, "{five:?}");
        assert!((five.iter().sum::<f32>() - 578.0).abs() < 1e-3, "{five:?}");

        let small = cell_widths(578.0, 5, true);
        assert!((small[4] - EMPTY_CELL_WIDTH).abs() < 1e-4, "{small:?}");
        assert!((small[1] - 416.0 / 3.0).abs() < 1e-3, "{small:?}");
        assert!(
            (small.iter().sum::<f32>() - 578.0).abs() < 1e-3,
            "{small:?}"
        );
        // Where a share is less than the small width, the shares are equal.
        assert_eq!(cell_widths(188.0, 5, true), [88.0, 25.0, 25.0, 25.0, 25.0]);
    }

    #[test]
    fn a_band_narrower_than_the_mark_cell_gives_the_mark_the_whole_of_it() {
        assert_eq!(cell_widths(60.0, 4, false), [60.0, 0.0, 0.0, 0.0]);
        assert_eq!(cell_widths(0.0, 4, false), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn the_cells_widths_do_not_depend_on_anything_but_the_width() {
        // The same width asked twice is the same split, which is what keeps a
        // cell where it is when the column it names changes.
        assert_eq!(cell_widths(700.0, 4, false), cell_widths(700.0, 4, false));
        assert!(cell_widths(700.0, 4, false)[1] > cell_widths(578.0, 4, false)[1]);
    }
}
