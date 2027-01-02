//! Which grid or curve each row of a split density belongs to, and how many of
//! them one mark has.

use std::cell::Cell;
use std::collections::HashMap;

use arrow::array::ArrayRef;
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use brightfield_spec::vocab::MarkKind;

use crate::channel::ChannelMap;
use crate::scale::ScaleSet;

use super::density::DensityAxis;
use super::{column_as_labels, density_curve, pixel_grid};

/// The most groups a density is split into. A column with more values than this
/// is one of measurements, and not of kinds
/// (deviations.yaml DEV-0042).
pub const MOST_GROUPS: usize = 100;

/// The most cells the grids of one mark have between them: two grids of the
/// largest size, or the hundred groups of a plot of 640 by 500 pixels at a pixel
/// to a cell. Each is a number, a mark for holding rows and, once drawn, four
/// bytes of picture, so the grids of a mark take under half a gigabyte.
const MOST_CELLS: usize = 2 * 4096 * 4096;

/// The most steps the curves of one mark take between them, a step being one
/// place of a curve weighing one pixel near it that holds rows of that curve
/// (`the_curve_many_values_share_is_no_more_work_than_another`). Two curves are
/// worked out whatever they take, which is an eighth of this at the 4,096 places
/// a curve has at most.
pub(super) const MOST_STEPS: usize = 1 << 28;

/// How many grids of `cells` cells one mark has. `capped` holds it to
/// [`MOST_GROUPS`] as well.
pub(super) fn most_grids(cells: usize, capped: bool) -> usize {
    let room = (MOST_CELLS / cells.max(1)).max(2);
    if capped {
        room.min(MOST_GROUPS)
    } else {
        room
    }
}

/// How many curves one mark has, each worked out at `places` places that weigh
/// at most `near` pixels.
pub(super) fn most_curves(places: usize, near: usize) -> usize {
    (MOST_STEPS / places.saturating_mul(near).max(1)).clamp(2, MOST_GROUPS)
}

thread_local! {
    static WORK: Cell<usize> = const { Cell::new(0) };
}

/// Count one more time that a mark's grids or its curves were worked out.
pub(super) fn note_work() {
    WORK.with(|work| work.set(work.get() + 1));
}

/// How many times this thread has worked out the grids or the curves of a mark,
/// for a test that a chart works each out once.
#[must_use]
pub fn work_done() -> usize {
    WORK.with(Cell::get)
}

/// `values` as text: a category's name, or a time as DuckDB's type prints it.
pub(super) fn as_words(values: &ArrayRef) -> Option<ArrayRef> {
    arrow::compute::cast(values, &DataType::Utf8).ok()
}

/// What each row of `batch` is called in `column`, for telling the groups it
/// splits a mark into apart.
pub(super) fn group_labels(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
    column_as_labels(batch, column).or_else(|| {
        let text = as_words(batch.column_by_name(column)?)?;
        let text = text.as_any().downcast_ref::<arrow::array::StringArray>()?;
        Some(text.iter().map(|v| v.map(str::to_string)).collect())
    })
}

/// The rows of a mark that are split into groups.
pub(super) struct Division {
    /// The rows that are drawn.
    pub(super) rows: Vec<usize>,
    /// What each row of the batch is called in each splitting column.
    pub(super) labels: Vec<Vec<Option<String>>>,
    /// How many groups have a place of their own.
    pub(super) most: usize,
}

/// The groups met so far, by what each of the splitting columns calls them. Once
/// there are `most` of them, a later one shares the last, so no row is lost.
pub(super) struct Groups<'a> {
    labels: &'a [Vec<Option<String>>],
    known: HashMap<Vec<Option<&'a str>>, usize>,
    most: usize,
}

impl<'a> Groups<'a> {
    pub(super) fn new(labels: &'a [Vec<Option<String>>], most: usize) -> Self {
        Self {
            labels,
            known: HashMap::new(),
            most,
        }
    }

    /// The place among the groups of the one `row` belongs to.
    pub(super) fn place(&mut self, row: usize) -> usize {
        let name: Vec<_> = self.labels.iter().map(|l| l[row].as_deref()).collect();
        let next = self.known.len().min(self.most - 1);
        *self.known.entry(name).or_insert(next)
    }

    /// How many groups have a place of their own and how many there are, where
    /// some share one.
    fn shared(&self) -> Option<(usize, usize)> {
        (self.known.len() > self.most).then(|| (self.most - 1, self.known.len()))
    }
}

/// How many of the values that split a density of `kind` are drawn on their own,
/// and how many values there are, where the rest are drawn together. The last
/// part is whether larger cells would draw more of them apart.
#[must_use]
pub fn groups_drawn_together(
    kind: MarkKind,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<(usize, usize, bool)> {
    use MarkKind as M;
    let Division { rows, labels, most } = match kind {
        M::DensityX | M::DensityY => {
            let axis = if kind == M::DensityY {
                DensityAxis::X
            } else {
                DensityAxis::Y
            };
            density_curve::split(axis, batch, channel_map, scales)?
        }
        M::Raster | M::Heatmap | M::Contour | M::Density | M::DenseLine | M::RasterTile => {
            pixel_grid::split(kind, batch, channel_map)?
        }
        _ => return None,
    };
    let mut groups = Groups::new(&labels, most);
    for row in rows {
        groups.place(row);
    }
    let (own, total) = groups.shared()?;
    let tiled = matches!(kind, M::DenseLine | M::RasterTile);
    let curve = matches!(kind, M::DensityX | M::DensityY);
    Some((own, total, !curve && (tiled || most < MOST_GROUPS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plot of an ordinary size has its hundred groups, and one of the largest
    /// grids still tells two apart.
    #[test]
    fn the_cells_of_a_mark_are_bounded_and_so_are_its_groups() {
        assert_eq!(most_grids(320 * 250, true), MOST_GROUPS);
        assert_eq!(most_grids(640 * 500, true), MOST_GROUPS);
        assert_eq!(most_grids(2000 * 1200, true), 13);
        assert_eq!(most_grids(4096 * 4096, true), 2);
        for cells in [1, 640 * 400, 2000 * 1200, 4096 * 4096] {
            assert!(most_grids(cells, false) * cells <= MOST_CELLS);
        }
        assert_eq!(most_curves(1024, 1024), MOST_GROUPS);
        assert_eq!(most_curves(4096, 4096), 16);
    }

    #[test]
    fn the_groups_past_the_most_share_the_last() {
        let labels = [(0..5).map(|i| Some(i.to_string())).collect::<Vec<_>>()];
        let mut groups = Groups::new(&labels, 3);
        let places: Vec<_> = [0, 1, 0, 2, 3, 4, 3, 1]
            .into_iter()
            .map(|row| groups.place(row))
            .collect();
        assert_eq!(places, [0, 1, 0, 2, 2, 2, 2, 1]);
        assert_eq!(groups.shared(), Some((2, 5)));
        let mut enough = Groups::new(&labels, 5);
        for row in 0..5 {
            enough.place(row);
        }
        assert_eq!(enough.shared(), None);
    }
}
