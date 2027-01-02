//! Which of the points a `density` works out are drawn, and the order they are
//! drawn in: what its `filter`, `sort`, `reverse` and `select` ask for, in that
//! order, as Observable Plot applies them.
//!
//! The points are cells of a grid and not rows of a table, so a sort goes by
//! where a cell is, by its density, or by a column of the group it is of.

use std::cmp::Ordering;
use std::collections::HashMap;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{RowSelect, Series, SortSpec, DENSITY_WORD};

use crate::channel::{Channel, ChannelMap};

use super::grid_field::by_density;
use super::stack::RowSortKeys;
use super::{column_as_labels, row_filter_mask};

/// One cell of a group's grid that has something in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GridCell {
    /// The place of its grid among the mark's.
    pub(super) field: usize,
    /// The row whose group it is of.
    pub(super) row: usize,
    /// How many cells it is from the low end of x, and of y.
    pub(super) place: (usize, usize),
    pub(super) density: f64,
}

/// Whether the group of each row is drawn: one whose `filter` does not hold is
/// counted for the scales and left out of the picture.
pub(super) fn shown_groups(batch: &RecordBatch, channel_map: &ChannelMap) -> Option<Vec<bool>> {
    row_filter_mask(batch, channel_map.group_filter()?)
}

/// What a sort compares two cells by.
enum By {
    Across,
    Up,
    Density,
    Group(RowSortKeys),
}

impl By {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap) -> Option<(Self, bool)> {
        let (by, descending) = match channel_map.style().sort.as_ref()? {
            SortSpec::None => return None,
            SortSpec::Column { name, descending } => {
                let along = |channel| channel_map.get(channel) == Some(name.as_str());
                let by = if along(Channel::X) {
                    Some(Self::Across)
                } else if along(Channel::Y) {
                    Some(Self::Up)
                } else if name == DENSITY_WORD || name == "value" {
                    batch
                        .column_by_name(name)
                        .is_none()
                        .then_some(Self::Density)
                } else {
                    None
                };
                (by, *descending)
            }
            SortSpec::Channel {
                channel,
                descending,
            } => {
                let by = match Channel::from_wire(channel)? {
                    Channel::X | Channel::X1 | Channel::X2 => Some(Self::Across),
                    Channel::Y | Channel::Y1 | Channel::Y2 => Some(Self::Up),
                    channel if by_density(channel_map, channel) => Some(Self::Density),
                    _ => None,
                };
                (by, *descending)
            }
        };
        match by {
            Some(by) => Some((by, descending)),
            None => Some((Self::Group(RowSortKeys::of(batch, channel_map)?), false)),
        }
    }

    fn compare(&self, a: &GridCell, b: &GridCell) -> Ordering {
        match self {
            Self::Across => a.place.0.cmp(&b.place.0),
            Self::Up => a.place.1.cmp(&b.place.1),
            Self::Density => a.density.total_cmp(&b.density),
            Self::Group(keys) => keys.cmp_rows(a.row, b.row),
        }
    }
}

/// Whether the `sort` of a mark that works its points out reads something of them:
/// where a point is, how dense, or a column of its group. True for a mark with no
/// such `sort`.
#[must_use]
pub fn sort_reads_a_point(batch: &RecordBatch, channel_map: &ChannelMap) -> bool {
    matches!(channel_map.style().sort, None | Some(SortSpec::None))
        || By::of(batch, channel_map).is_some()
}

/// Put `cells` in the order the mark's `sort` and `reverse` ask for. Whether
/// either was written.
pub(super) fn put_in_order(
    cells: &mut [GridCell],
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> bool {
    let style = channel_map.style();
    if let Some((by, descending)) = By::of(batch, channel_map) {
        cells.sort_by(|a, b| {
            let found = by.compare(a, b);
            if descending {
                found.reverse()
            } else {
                found
            }
        });
    }
    if style.reverse {
        cells.reverse();
    }
    style.sort.is_some() || style.reverse
}

/// The name of the series each row's group is in, which a `select` picks one thing
/// from each of: its `z`, or else its colour. `None` for a mark of one series.
pub(super) fn series_names(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<Vec<Option<String>>> {
    let series = match &channel_map.style().series {
        Series::Column(name) => Some(name.as_str()),
        Series::One => None,
        Series::ByColour => [Channel::Fill, Channel::Stroke]
            .into_iter()
            .filter(|channel| channel_map.colour(*channel).is_none())
            .find_map(|channel| channel_map.get(channel)),
    };
    series.and_then(|name| column_as_labels(batch, name))
}

/// The cells of `cells` that are drawn, in the order they are drawn in.
pub(super) fn arranged(
    mut cells: Vec<GridCell>,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Vec<GridCell> {
    if let Some(shown) = shown_groups(batch, channel_map) {
        cells.retain(|cell| shown[cell.row]);
    }
    put_in_order(&mut cells, batch, channel_map);
    let Some(select) = channel_map.style().select else {
        return cells;
    };
    let names = series_names(batch, channel_map);
    let mut picked: HashMap<Option<&str>, (usize, GridCell)> = HashMap::new();
    for (at, cell) in cells.iter().enumerate() {
        let name = names.as_ref().and_then(|names| names[cell.row].as_deref());
        let held = picked.entry(name).or_insert((at, *cell));
        let better = match select {
            RowSelect::First => false,
            RowSelect::Last => true,
            RowSelect::MinX => cell.place.0 < held.1.place.0,
            RowSelect::MaxX => cell.place.0 > held.1.place.0,
            RowSelect::MinY => cell.place.1 < held.1.place.1,
            RowSelect::MaxY => cell.place.1 > held.1.place.1,
        };
        if better {
            *held = (at, *cell);
        }
    }
    let mut picked: Vec<(usize, GridCell)> = picked.into_values().collect();
    picked.sort_by_key(|(at, _)| *at);
    picked.into_iter().map(|(_, cell)| cell).collect()
}
