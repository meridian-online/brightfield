//! Cell mark renderer (`cell`, `cellX`, and `cellY` categorical grids).

use arrow::record_batch::RecordBatch;
use kurbo::Rect;
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet, SequentialScheme};

use super::outline::{augment_stroke_ramp, is_filled, outline_stroke, Outline};
use super::{
    apply_highlight, column_as_f64, draw_rect_shape, inset_rect_sides, mark_side_insets,
    position_keys, rect_radii, FillColour, HighlightState, MarkRenderer,
};

/// Which axes a cell mark requires bands on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CellAxis {
    /// `cell`: requires bands on both `x` and `y`.
    #[default]
    Both,
    /// `cellX`: requires a band on `x`; spans the plot vertically when `y` is
    /// absent.
    X,
    /// `cellY`: requires a band on `y`; spans the plot horizontally when `x`
    /// is absent.
    Y,
}

/// Renders one filled rect per occupied band cell: a categorical `x × y`
/// matrix for `cell`, or a single-band strip spanning the plot along the
/// omitted axis for `cellX` and `cellY`.
///
/// A NUMERIC fill maps through the Fill [`Scale::Sequential`] built in
/// [`Self::augment_scales`] — generic column inference types a numeric fill
/// Linear, so the ramp must be built here. A Utf8 fill keeps the existing
/// categorical Colour path (`FillColour`) untouched.
#[derive(Debug, Clone, Copy, Default)]
pub struct CellRenderer {
    /// Which band axis form this renderer draws (`cell`, `cellX`, `cellY`).
    pub axis: CellAxis,
    /// The continuous colour scheme for numeric fills (default viridis).
    pub scheme: SequentialScheme,
}

/// Placed cell rectangles `(row, rect)`, shared between [`CellRenderer`] and
/// `mark::drawn` so hit-testing matches what is drawn.
pub(super) fn cell_rects(
    axis: CellAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<(usize, Rect)>> {
    let x_band = match channel_map.get(Channel::X) {
        Some(col) => {
            let scale = scales.get(Channel::X)?;
            let bw = scale.band_width()?;
            let keys = position_keys(batch, col, scale)?;
            Some((scale, bw, keys))
        }
        None if axis == CellAxis::Y => None,
        None => return None,
    };
    let y_band = match channel_map.get(Channel::Y) {
        Some(col) => {
            let scale = scales.get(Channel::Y)?;
            let bh = scale.band_width()?;
            let keys = position_keys(batch, col, scale)?;
            Some((scale, bh, keys))
        }
        None if axis == CellAxis::X => None,
        None => return None,
    };
    let frame = (x_band.is_none() || y_band.is_none())
        .then(|| {
            scales.plot_frame().or_else(|| {
                let (xs, ys) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
                Some((
                    xs.range_start(),
                    xs.range_end(),
                    ys.range_start(),
                    ys.range_end(),
                ))
            })
        })
        .flatten();
    if (x_band.is_none() || y_band.is_none()) && frame.is_none() {
        return None;
    }

    let insets = mark_side_insets(channel_map);
    let mut out = Vec::with_capacity(batch.num_rows());
    for i in 0..batch.num_rows() {
        let (x0, x1) = match (&x_band, frame) {
            (Some((scale, bw, keys)), _) => {
                let Some(xc) = keys[i].as_deref() else {
                    continue;
                };
                let Some(cx) = scale.map_category(xc) else {
                    continue;
                };
                (cx - bw / 2.0, cx + bw / 2.0)
            }
            (None, Some((fx0, fx1, _, _))) => (fx0, fx1),
            (None, None) => return None,
        };
        let (y0, y1) = match (&y_band, frame) {
            (Some((scale, bh, keys)), _) => {
                let Some(yc) = keys[i].as_deref() else {
                    continue;
                };
                let Some(cy) = scale.map_category(yc) else {
                    continue;
                };
                (cy - bh / 2.0, cy + bh / 2.0)
            }
            (None, Some((_, _, fy0, fy1))) => (fy0, fy1),
            (None, None) => return None,
        };
        let Some(cell) = inset_rect_sides(x0, y0, x1, y1, insets) else {
            continue;
        };
        out.push((i, cell));
    }
    Some(out)
}

impl MarkRenderer for CellRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Fill, Channel::Stroke]
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(cells) = cell_rects(self.axis, batch, channel_map, scales) else {
            return;
        };

        // Numeric fill values (None for a Utf8 / absent fill — those take the
        // categorical FillColour path below).
        let fill_vals = channel_map
            .get(Channel::Fill)
            .and_then(|c| column_as_f64(batch, c));
        let fill_ramp = match scales.get(Channel::Fill) {
            Some(scale @ Scale::Sequential { .. }) => Some(scale),
            _ => None,
        };
        let fill_colour = FillColour::of(scales, channel_map, batch);

        let (rx, ry) = rect_radii(channel_map);
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);

        for (i, cell) in cells {
            let colour = match (&fill_ramp, fill_vals.as_ref().and_then(|v| v[i])) {
                (Some(ramp), Some(value)) => Color::new(ramp.map_continuous(value)),
                // A ramp-backed numeric fill whose value is NULL at this row is
                // genuinely NULL — render NULL ink, never a colour a scheme
                // value could produce (the NULL-reads-as-high bug).
                (Some(_), None) if fill_vals.is_some() => scales.ink().null,
                _ => fill_colour.resolve(i),
            };
            let colour = apply_highlight(colour, i, highlight);
            let line = outline
                .as_ref()
                .map(|stroke| apply_highlight(stroke.colour(i), i, highlight));
            draw_rect_shape(
                &paint,
                scene,
                i,
                cell,
                (rx, ry),
                (filled.then_some(colour), line),
            );
        }
    }

    /// Build the numeric-fill → colour ramp under [`Channel::Fill`]. Generic
    /// column inference types a numeric fill Linear (the recon's trap), so a
    /// non-colour Fill scale is REPLACED with a Sequential running `[min, max]`
    /// of the rows drawn. A co-rendered
    /// Sequential unions its domain (keeping the first's stops, mirroring
    /// raster); a categorical Colour Fill (Utf8 fill, or a sibling's swatches)
    /// is left untouched.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        _x_range: (f64, f64),
        _y_range: (f64, f64),
    ) {
        augment_stroke_ramp(self.scheme, scales, batch, channel_map);
        let Some(fill_col) = channel_map.get(Channel::Fill) else {
            return;
        };
        // A Utf8 fill reads as None here, leaving the Colour path untouched.
        let Some(vals) = column_as_f64(batch, fill_col) else {
            return;
        };
        let lo = vals.iter().flatten().cloned().fold(f64::INFINITY, f64::min);
        let hi = vals
            .iter()
            .flatten()
            .cloned()
            .fold(f64::NEG_INFINITY, f64::max);
        if !(lo.is_finite() && hi.is_finite()) {
            return;
        }
        // The rows' own ends, as the dot's ramp runs.
        let (d0, d1) = (lo, hi);

        let merged = match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => Some(Scale::Sequential {
                domain_min: domain_min.min(d0),
                domain_max: domain_max.max(d1),
                stops: stops.clone(),
            }),
            Some(Scale::Colour { .. }) => None, // categorical fill wins
            // Replace the inferred Linear (or synthesise from scratch).
            _ => Some(Scale::Sequential {
                domain_min: d0,
                domain_max: d1,
                stops: self.scheme.stops(),
            }),
        };
        if let Some(scale) = merged {
            scales.insert(Channel::Fill, scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale, ScaleSet, SequentialScheme};

    use super::super::count_scene_paths;
    use super::super::tests::packed;
    use super::{CellRenderer, MarkRenderer};

    /// A cell's ramp runs from the column's smallest value, not from zero.
    #[test]
    fn a_non_negative_cell_ramp_starts_at_the_columns_minimum() {
        let batch = cell_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "slot".to_string());
        cm.insert(Channel::Y, "day".to_string());
        cm.insert(Channel::Fill, "value".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        CellRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!((*domain_min, *domain_max), (1.0, 8.0)),
            other => panic!("a number fill builds a ramp, got {other:?}"),
        }
    }

    /// Pre-aggregated cell fixture: 2 days × 2 slots with a numeric value and a
    /// categorical grade per pair.
    fn cell_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("day", DataType::Utf8, false),
            Field::new("slot", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
            Field::new("grade", DataType::Utf8, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["Mon", "Mon", "Tue", "Tue"])),
                Arc::new(StringArray::from(vec!["am", "pm", "am", "pm"])),
                Arc::new(Float64Array::from(vec![1.0, 4.0, 2.0, 8.0])),
                Arc::new(StringArray::from(vec!["a", "b", "a", "b"])),
            ],
        )
        .unwrap()
    }

    // one rect per occupied (x category, y category) pair, positioned
    // on the two Band scales, with distinct numeric fill values encoding
    // distinct ramp colours (probed via draw_data per the #36 precedent).
    #[test]
    fn cell_renders_rect_per_category_pair() {
        let batch = cell_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "slot".to_string());
        cm.insert(Channel::Y, "day".to_string());
        cm.insert(Channel::Fill, "value".to_string());
        let renderer = CellRenderer::default();
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(
            matches!(scales.get(Channel::X), Some(Scale::Band { .. }))
                && matches!(scales.get(Channel::Y), Some(Scale::Band { .. })),
            "cell rides the existing per-channel Band inference on both axes"
        );

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            4,
            "one rect per occupied category pair"
        );
        let ramp = scales.get(Channel::Fill).expect("fill ramp built");
        let expected: std::collections::HashSet<u32> = [1.0, 4.0, 2.0, 8.0]
            .iter()
            .map(|v| packed(ramp.map_continuous(*v)))
            .collect();
        assert_eq!(
            expected.len(),
            4,
            "the four values encode four distinct colours"
        );
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn, expected,
            "cell fills are the ramp samples of the values"
        );
    }

    // augment_scales runs the Fill Sequential domain [min, max] of the rows
    // drawn, REPLACING the Linear a numeric fill otherwise infers (the trap),
    // unioning with a co-rendered Sequential, and leaving a categorical Colour
    // fill untouched.
    #[test]
    fn cell_augment_scales_anchors_sequential_domain() {
        let batch = cell_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "slot".to_string());
        cm.insert(Channel::Y, "day".to_string());
        cm.insert(Channel::Fill, "value".to_string());
        let renderer = CellRenderer {
            axis: super::CellAxis::Both,
            scheme: SequentialScheme::Blues,
        };

        // min >= 0 (values 1..8): the inferred Linear is replaced by a
        // Sequential running from the column's minimum, with the scheme's stops.
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(
            matches!(scales.get(Channel::Fill), Some(Scale::Linear { .. })),
            "precondition: generic inference types the numeric fill Linear"
        );
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => {
                assert!(
                    (domain_min - 1.0).abs() < f64::EPSILON,
                    "a non-negative column still starts at its minimum"
                );
                assert!((domain_max - 8.0).abs() < f64::EPSILON);
                assert_eq!(
                    stops,
                    &SequentialScheme::Blues.stops(),
                    "stops match the scheme"
                );
            }
            other => panic!("expected a Fill Sequential, got {other:?}"),
        }

        // min < 0: the domain is [min, max], not forced through zero.
        let neg_schema = Arc::new(Schema::new(vec![
            Field::new("day", DataType::Utf8, false),
            Field::new("slot", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let neg = RecordBatch::try_new(
            neg_schema,
            vec![
                Arc::new(StringArray::from(vec!["Mon", "Tue"])),
                Arc::new(StringArray::from(vec!["am", "pm"])),
                Arc::new(Float64Array::from(vec![-3.0, 5.0])),
            ],
        )
        .unwrap();
        let mut neg_scales = infer_scales(&neg, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut neg_scales, &neg, &cm, (40.0, 600.0), (450.0, 20.0));
        match neg_scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }) => {
                assert!(
                    (domain_min - (-3.0)).abs() < f64::EPSILON,
                    "min < 0 keeps the data min"
                );
                assert!((domain_max - 5.0).abs() < f64::EPSILON);
            }
            other => panic!("expected a Fill Sequential, got {other:?}"),
        }

        // A co-rendered Sequential unions (keeping the first's stops); a
        // categorical Colour fill survives untouched.
        let mut union = ScaleSet::new();
        union.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 100.0,
                stops: SequentialScheme::Viridis.stops(),
            },
        );
        renderer.augment_scales(&mut union, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        match union.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_max, stops, ..
            }) => {
                assert_eq!(*domain_max, 100.0, "union keeps the wider domain");
                assert_eq!(
                    stops,
                    &SequentialScheme::Viridis.stops(),
                    "first scale's stops win"
                );
            }
            other => panic!("expected a unioned Sequential, got {other:?}"),
        }
        let mut colour = ScaleSet::new();
        colour.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".to_string()],
                palette: vec![[0.1, 0.2, 0.3, 1.0]],
            },
        );
        renderer.augment_scales(&mut colour, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(
            matches!(colour.get(Channel::Fill), Some(Scale::Colour { .. })),
            "a categorical Colour fill wins over the numeric ramp"
        );
    }

    // a Utf8 fill keeps the existing categorical Colour behaviour —
    // augment_scales leaves the inferred Colour scale alone and the rects draw
    // in palette colours through FillColour, exactly as before.
    #[test]
    fn cell_utf8_fill_keeps_colour_path() {
        let batch = cell_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "slot".to_string());
        cm.insert(Channel::Y, "day".to_string());
        cm.insert(Channel::Fill, "grade".to_string());
        let renderer = CellRenderer::default();
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let (cat_a, cat_b) = match scales.get(Channel::Fill) {
            Some(scale @ Scale::Colour { .. }) => (
                scale.map_colour("a").expect("category a"),
                scale.map_colour("b").expect("category b"),
            ),
            other => panic!("Utf8 fill must keep the categorical Colour scale, got {other:?}"),
        };

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 4, "one rect per category pair");
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([packed(cat_a), packed(cat_b)]),
            "cells draw in the categorical palette colours"
        );
    }

    #[test]
    fn cell_x_and_cell_y_span_the_plot_along_the_omitted_axis_and_support_elliptical_radii() {
        let batch = cell_batch();
        let mut cm_x = ChannelMap::new();
        cm_x.insert(Channel::X, "slot".to_string());
        cm_x.insert(Channel::Fill, "grade".to_string());
        let mut scales = infer_scales(&batch, &cm_x, (40.0, 280.0), (170.0, 20.0));
        scales.set_plot_frame((40.0, 280.0, 20.0, 170.0));

        let rects_x =
            super::cell_rects(super::CellAxis::X, &batch, &cm_x, &scales).expect("cellX spans y");
        assert_eq!(rects_x.len(), 4);
        for (_, rect) in &rects_x {
            assert!((rect.y0 - 20.0).abs() < 1e-6);
            assert!((rect.y1 - 170.0).abs() < 1e-6);
        }

        let mut cm_y = ChannelMap::new();
        cm_y.insert(Channel::Y, "day".to_string());
        cm_y.insert(Channel::Fill, "grade".to_string());
        let mut scales_y = infer_scales(&batch, &cm_y, (40.0, 280.0), (170.0, 20.0));
        scales_y.set_plot_frame((40.0, 280.0, 20.0, 170.0));
        let rects_y =
            super::cell_rects(super::CellAxis::Y, &batch, &cm_y, &scales_y).expect("cellY spans x");
        assert_eq!(rects_y.len(), 4);
        for (_, rect) in &rects_y {
            assert!((rect.x0 - 40.0).abs() < 1e-6);
            assert!((rect.x1 - 280.0).abs() < 1e-6);
        }

        // Elliptical corner radii (`rx != ry`) change the rendered path.
        let mut plain = Scene::new();
        let renderer = CellRenderer {
            axis: super::CellAxis::X,
            scheme: SequentialScheme::default(),
        };
        renderer.render(&mut plain, &batch, &cm_x, &scales, None);
        let mut rounded_cm = cm_x.clone();
        rounded_cm.set_style(brightfield_spec::layout::MarkStyle {
            rx: Some(6.0),
            ry: Some(12.0),
            ..Default::default()
        });
        let mut rounded = Scene::new();
        renderer.render(&mut rounded, &batch, &rounded_cm, &scales, None);
        assert_ne!(plain.encoding().path_data, rounded.encoding().path_data);
    }
}
