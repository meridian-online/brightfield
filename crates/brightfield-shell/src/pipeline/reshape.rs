//! Spec geometry helpers for tile heights, grid scale overrides, and column stacking.

use brightfield_spec::ast::{Component, ConcatNode, PlotNode, SpaceNode, SpecValue};
use brightfield_spec::layout::ScaleType;
use brightfield_spec::Spec;

use super::live::GridAttrTarget;

/// Write `points` as a plot's declared `key` (`"width"` or `"height"`), and
/// say whether the value moved — the numeric comparison
/// [`LiveDashboard::set_page_widths`](super::LiveDashboard::set_page_widths) needs.
///
/// The two arms are the layout's own: `brightfield_spec::layout` reads a
/// declared dimension as an integer or as a float and defaults where it is
/// neither, so a comparison that tested the `SpecValue` for equality would
/// call an unchanged 620 news on the frame after the first write.
fn set_declared_dimension(plot: &mut PlotNode, key: &str, points: f64) -> bool {
    let current = match plot.attributes.get(key) {
        #[allow(clippy::cast_precision_loss)]
        Some(SpecValue::Integer(n)) => Some(*n as f64),
        Some(SpecValue::Float(f)) => Some(*f),
        _ => None,
    };
    if current == Some(points) {
        return false;
    }
    plot.attributes
        .insert(key.to_string(), SpecValue::Float(points));
    true
}

pub(super) fn set_declared_width(plot: &mut PlotNode, points: f64) -> bool {
    set_declared_dimension(plot, "width", points)
}

fn set_column_item_height(item: &mut Component, height: f64) {
    match item {
        Component::Plot(plot) => {
            set_declared_dimension(plot, "height", height);
        }
        Component::VConcat(concat) => {
            for child in &mut concat.items {
                set_column_item_height(child, height);
            }
        }
        _ => {}
    }
}

fn apply_tile_height_to_vconcat(col: &mut ConcatNode, tile_h: f64, viewport_h: f64) {
    let mut count = 0usize;
    for item in &mut col.items {
        if is_column_plot_item(item) {
            set_column_item_height(item, tile_h);
            count += 1;
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let excess = (viewport_h - count as f64 * tile_h).max(0.0);
    if excess > 0.0 {
        col.items.push(Component::VSpace(SpaceNode {
            value: SpecValue::Float(excess),
        }));
    }
}

/// Clone `spec` for tile-height placement, holding each column tile at
/// `tile_h` and padding the column container with a trailing `vspace` if
/// `viewport_h` exceeds the stack so tiles do not stretch taller than
/// `tile_h`.
pub(super) fn spec_with_column_tile_height(
    spec: &Spec,
    column_stacked: bool,
    tile_h: f64,
    viewport_h: f64,
) -> Spec {
    let mut cloned = spec.clone();
    match cloned.root.as_mut() {
        Some(Component::HConcat(row)) if !column_stacked => {
            if let Some(Component::VConcat(col)) = row.items.last_mut() {
                apply_tile_height_to_vconcat(col, tile_h, viewport_h);
            }
        }
        Some(Component::VConcat(col)) if column_stacked => {
            apply_tile_height_to_vconcat(col, tile_h, viewport_h);
        }
        Some(Component::VConcat(col)) if col.items.len() == 1 => {
            if let Some(Component::HConcat(row)) = col.items.first_mut() {
                if !row.items.is_empty() && row.items.iter().all(is_column_plot_item) {
                    for item in &mut row.items {
                        set_column_item_height(item, tile_h);
                    }
                    let excess = (viewport_h - tile_h).max(0.0);
                    if excess > 0.0 {
                        col.items.push(Component::VSpace(SpaceNode {
                            value: SpecValue::Float(excess),
                        }));
                    }
                }
            }
        }
        _ => {}
    }
    cloned
}

pub(super) fn desired_grid_attr(
    target: &GridAttrTarget,
    baseline: Option<&SpecValue>,
) -> Option<SpecValue> {
    match target {
        GridAttrTarget::Scale(scale) => match scale {
            ScaleType::Log => Some(SpecValue::String("log".to_string())),
            ScaleType::Symlog => Some(SpecValue::String("symlog".to_string())),
            ScaleType::Linear => match baseline {
                None => None,
                Some(SpecValue::String(s)) if s == "linear" => baseline.cloned(),
                Some(_) => Some(SpecValue::String("linear".to_string())),
            },
        },
        GridAttrTarget::Value(val) => val.clone(),
    }
}

pub(super) fn restore_plot_attr(plot: &mut PlotNode, key: &str, value: Option<SpecValue>) -> bool {
    match value {
        Some(val) => {
            if plot.attributes.get(key) == Some(&val) {
                return false;
            }
            plot.attributes.insert(key.to_string(), val);
            true
        }
        None => plot.attributes.shift_remove(key).is_some(),
    }
}

fn set_declared_size(plot: &mut PlotNode, width: u32, height: u32) {
    plot.attributes
        .insert("width".to_string(), SpecValue::Float(f64::from(width)));
    plot.attributes
        .insert("height".to_string(), SpecValue::Float(f64::from(height)));
}

fn is_column_plot_item(item: &Component) -> bool {
    match item {
        Component::Plot(_) => true,
        Component::VConcat(concat) => {
            concat
                .items
                .first()
                .is_some_and(|first| matches!(first, Component::Plot(_)))
                && concat
                    .items
                    .iter()
                    .skip(1)
                    .all(|rest| matches!(rest, Component::Legend(_)))
        }
        _ => false,
    }
}

fn resize_column_item(item: &Component, width: u32, height: u32) -> Component {
    match item {
        Component::Plot(plot) => {
            let mut resized = plot.clone();
            set_declared_size(&mut resized, width, height);
            Component::Plot(resized)
        }
        Component::VConcat(concat) => Component::VConcat(ConcatNode {
            items: concat
                .items
                .iter()
                .map(|child| resize_column_item(child, width, height))
                .collect(),
            title: concat.title.clone(),
        }),
        other => other.clone(),
    }
}

pub(super) fn reshape_column_stack_root(root: &Component, stack: bool) -> Option<Component> {
    if stack {
        let Component::HConcat(row) = root else {
            return None;
        };
        let [Component::VConcat(left), Component::HSpace(_), Component::VConcat(right)] =
            row.items.as_slice()
        else {
            return None;
        };
        let [hero, Component::VSpace(_)] = left.items.as_slice() else {
            return None;
        };
        if !is_column_plot_item(hero)
            || right.items.is_empty()
            || !right.items.iter().all(is_column_plot_item)
        {
            return None;
        }
        let mut stacked = Vec::with_capacity(1 + right.items.len());
        stacked.push(resize_column_item(
            hero,
            crate::dashboard::COLUMN_TILE_WIDTH,
            crate::dashboard::COLUMN_TILE_HEIGHT,
        ));
        for item in &right.items {
            stacked.push(resize_column_item(
                item,
                crate::dashboard::COLUMN_TILE_WIDTH,
                crate::dashboard::COLUMN_TILE_HEIGHT,
            ));
        }
        Some(Component::VConcat(ConcatNode {
            items: stacked,
            title: row.title.clone(),
        }))
    } else {
        let Component::VConcat(col) = root else {
            return None;
        };
        if col.items.len() < 2 {
            return None;
        }
        let hero = resize_column_item(
            &col.items[0],
            crate::dashboard::HERO_WIDTH,
            crate::dashboard::HERO_HEIGHT,
        );
        let rest = col.items[1..]
            .iter()
            .map(|item| {
                resize_column_item(
                    item,
                    crate::dashboard::COLUMN_TILE_WIDTH,
                    crate::dashboard::COLUMN_TILE_HEIGHT,
                )
            })
            .collect();
        Some(Component::HConcat(ConcatNode {
            items: vec![
                Component::VConcat(ConcatNode {
                    items: vec![
                        hero,
                        Component::VSpace(SpaceNode {
                            value: SpecValue::Float(f64::from(crate::dashboard::HERO_BOUND)),
                        }),
                    ],
                    title: None,
                }),
                Component::HSpace(SpaceNode {
                    value: SpecValue::Float(f64::from(crate::dashboard::HERO_GUTTER)),
                }),
                Component::VConcat(ConcatNode {
                    items: rest,
                    title: None,
                }),
            ],
            title: col.title.clone(),
        }))
    }
}

fn parse_indexed_tail(rest: &str) -> Option<(usize, &str)> {
    let (idx_str, tail) = rest.split_once(']')?;
    if !tail.is_empty() && !tail.starts_with('/') {
        return None;
    }
    let index = idx_str.parse::<usize>().ok()?;
    Some((index, tail))
}

/// Map a plot path or nested node prefix from the stacked `vconcat` column
/// form back to its canonical unstacked `hconcat` plot path.
#[must_use]
pub(crate) fn canonical_path_for_stacked(path: &str) -> String {
    let Some((index, tail)) = path
        .strip_prefix("root/vconcat[")
        .and_then(parse_indexed_tail)
    else {
        return path.to_string();
    };
    if index == 0 {
        format!("root/hconcat[0]/vconcat[0]{tail}")
    } else {
        format!("root/hconcat[2]/vconcat[{}]{tail}", index - 1)
    }
}

/// Map a plot path or nested node prefix from the canonical unstacked
/// `hconcat` form to the live stacked `vconcat` plot path when
/// [`LiveDashboard::is_column_stacked`](super::LiveDashboard::is_column_stacked) holds.
#[must_use]
pub(crate) fn stacked_path_for_canonical(path: &str) -> String {
    if let Some(tail) = path.strip_prefix("root/hconcat[0]/vconcat[0]") {
        if tail.is_empty() || tail.starts_with('/') {
            return format!("root/vconcat[0]{tail}");
        }
        return path.to_string();
    }
    let Some((index, tail)) = path
        .strip_prefix("root/hconcat[2]/vconcat[")
        .and_then(parse_indexed_tail)
    else {
        return path.to_string();
    };
    format!("root/vconcat[{}]{tail}", index + 1)
}

/// The spacer that holds the hero short of the page's height, in a spec shaped
/// as [`crate::dashboard::Dashboard::to_spec`] writes one: the last item of the
/// `vconcat` that is the first item of the root `hconcat`.
///
/// `None` for a spec of another shape, and the match is the whole of that
/// judgement — an authored `hconcat` whose first item happens to be a `vconcat`
/// ending in a `vspace` is a spec that asked for exactly this and gets it. The
/// shape is matched here rather than a marker being written into the emitted
/// source, because a spec is a file a reader edits and a magic comment they
/// could delete would take the map's axis with it.
pub(super) fn hero_bound_spacer(spec: &mut Spec) -> Option<&mut SpaceNode> {
    let Some(Component::HConcat(row)) = spec.root.as_mut() else {
        return None;
    };
    let Some(Component::VConcat(column)) = row.items.first_mut() else {
        return None;
    };
    match column.items.last_mut() {
        Some(Component::VSpace(space)) => Some(space),
        _ => None,
    }
}
