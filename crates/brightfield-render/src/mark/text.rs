//! Text label mark renderer (`text`).

use arrow::array::{Array, Float64Array};
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use vello::Scene;

use crate::channel::{Channel, ChannelMap, AGGREGATE_LABEL_COL};
use crate::layout::Insets;
use crate::scale::ScaleSet;
use crate::text::{draw_text, measure_width, TextAnchor};

use super::{
    apply_highlight, column_as_f64, column_as_string, position_keys, resolve_position, FillColour,
    HighlightState, MarkOpacity, MarkRenderer,
};

/// Font size for text-mark labels, in logical pixels.
pub(super) const TEXT_MARK_SIZE: f32 = 11.0;

/// How far a line of text rises above its baseline, as a share of its size:
/// Inter's capitals and figures are 0.73 of it.
const RISE: f64 = 0.75;

/// How far a line of text falls below its baseline, as a share of its size.
const FALL: f64 = 0.25;

/// The step a label's room beside its place is rounded up to, in pixels, so a
/// digit more or less as a brush moves seldom moves the axis.
const REACH_STEP: f64 = 8.0;

/// The most room a label takes from one side of a plot, in pixels. A longer one
/// is cut at the frame rather than leaving the bars no width.
const REACH_MOST: f64 = 64.0;

/// Renders a `text` mark: a string label centred at each `(x, y)` data position.
/// The label content comes from the `text` channel: a string column as it is,
/// or a number column as `column_as_labels` writes its numbers, or a summary
/// (`text: {avg: wind}`) as `summary_label` rounds it; `x`/`y`
/// position it (numeric or categorical, like the dot mark). A row with no label
/// or an unresolvable position is skipped.
pub struct TextRenderer;

impl MarkRenderer for TextRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let x_col = match channel_map.get(Channel::X) {
            Some(c) => c,
            None => return,
        };
        let y_col = match channel_map.get(Channel::Y) {
            Some(c) => c,
            None => return,
        };
        let text_col = match channel_map.get(Channel::Text) {
            Some(c) => c,
            None => return,
        };
        let x_scale = match scales.get(Channel::X) {
            Some(s) => s,
            None => return,
        };
        let y_scale = match scales.get(Channel::Y) {
            Some(s) => s,
            None => return,
        };

        let x_f64 = column_as_f64(batch, x_col);
        let x_str = position_keys(batch, x_col, x_scale);
        let y_f64 = column_as_f64(batch, y_col);
        let y_str = position_keys(batch, y_col, y_scale);
        let labels = match printed(batch, text_col) {
            Some(v) => v,
            None => return,
        };
        let dx = channel_map.dx().unwrap_or(0.0);
        let dy = channel_map.dy().unwrap_or(0.0);
        let font_size = channel_map.font_size().unwrap_or(TEXT_MARK_SIZE);
        let opacity = MarkOpacity::of(channel_map, batch);
        let fill_colour = FillColour::of(scales, channel_map, batch);

        for i in 0..batch.num_rows() {
            let label = match labels.get(i).and_then(|o| o.as_deref()) {
                Some(s) => s,
                None => continue,
            };
            let px = match resolve_position(
                x_scale,
                x_f64.as_ref().and_then(|v| v[i]),
                x_str.as_ref().and_then(|v| v[i].as_deref()),
            ) {
                Some(p) => p,
                None => continue,
            };
            let py = match resolve_position(
                y_scale,
                y_f64.as_ref().and_then(|v| v[i]),
                y_str.as_ref().and_then(|v| v[i].as_deref()),
            ) {
                Some(p) => p,
                None => continue,
            };
            let colour = opacity.apply(apply_highlight(fill_colour.resolve(i), i, highlight), i);
            draw_text(
                scene,
                label,
                px + dx,
                py + dy,
                font_size,
                colour,
                TextAnchor::Middle,
            );
        }
    }

    /// The room a label moved off its place by `dx` or `dy` needs on the side it
    /// was moved towards: the move, and the label's own extent beyond it.
    fn reach(&self, batch: &RecordBatch, channel_map: &ChannelMap) -> Insets {
        let dx = channel_map.dx().unwrap_or(0.0);
        let dy = channel_map.dy().unwrap_or(0.0);
        let size = channel_map.font_size().unwrap_or(TEXT_MARK_SIZE);
        let mut reach = Insets::default();
        if dy < 0.0 {
            reach.top = (f64::from(size).mul_add(RISE, -dy)).min(REACH_MOST);
        } else if dy > 0.0 {
            reach.bottom = (f64::from(size).mul_add(FALL, dy)).min(REACH_MOST);
        }
        if dx != 0.0 {
            let widest = channel_map
                .get(Channel::Text)
                .and_then(|column| printed(batch, column))
                .into_iter()
                .flatten()
                .flatten()
                .map(|label| measure_width(&label, size))
                .fold(0.0, f64::max);
            let beside = ((dx.abs() + widest / 2.0) / REACH_STEP).ceil() * REACH_STEP;
            let beside = beside.min(REACH_MOST);
            if dx > 0.0 {
                reach.right = beside;
            } else {
                reach.left = beside;
            }
        }
        reach
    }
}

/// What a text mark prints for each row of `batch` from its label's column: a
/// summary's figure rounded by [`summary_label`], or the column as
/// [`column_as_labels`] writes it. A summary that is a date or a word, the
/// largest or smallest of its column, is written as the column's own are.
pub(super) fn printed(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
    let written = column_as_labels(batch, column)?;
    if column != AGGREGATE_LABEL_COL || column_as_string(batch, column).is_some() {
        return Some(written);
    }
    let figures = column_as_f64(batch, column)?;
    Some(
        figures
            .into_iter()
            .map(|v| v.and_then(summary_label))
            .collect(),
    )
}

/// A figure worked out over a group, as a label prints it: to three significant
/// digits, with no digit left of the point rounded away and no trailing zeros,
/// so an average of 3.6692667706708 reads `3.67` and a count of 641 reads
/// `641`. A column's own values are printed as the table holds them
/// ([`column_as_labels`]); a figure worked out has no digits of its own to keep.
/// A NaN or infinite figure gets no label.
fn summary_label(v: f64) -> Option<String> {
    if !v.is_finite() {
        return None;
    }
    if v == 0.0 {
        return Some("0".to_string());
    }
    #[allow(clippy::cast_possible_truncation)]
    let magnitude = v.abs().log10().floor() as i32;
    let decimals = usize::try_from(2 - magnitude).unwrap_or(0).min(12);
    let written = format!("{v:.decimals$}");
    let trimmed = if written.contains('.') {
        written.trim_end_matches('0').trim_end_matches('.')
    } else {
        written.as_str()
    };
    Some(if trimmed == "-0" { "0" } else { trimmed }.to_string())
}

/// One column's values as a text mark's labels: [`column_as_string`]'s
/// strings, or, for a number column, each number written out from the type
/// the table holds it in.
///
/// An integer is written exactly; a float as the shortest decimal that reads
/// back as the same value of its own width, so a `FLOAT` 67.85 is `67.85`
/// and not the digits of its widening to a double, and a whole one without a
/// fractional part (`2024`, and `0` for a negative zero); a `DECIMAL` as
/// arrow writes it, with exactly its scale's digits (`12.10`). No grouping
/// separator and no rounding. A NaN or infinite value gets no label, and
/// neither does a timestamp column, which is not a number to a reader.
pub(crate) fn column_as_labels(batch: &RecordBatch, col_name: &str) -> Option<Vec<Option<String>>> {
    if let Some(strings) = column_as_string(batch, col_name) {
        return Some(strings);
    }
    number_labels(
        batch
            .column(batch.schema().index_of(col_name).ok()?)
            .as_ref(),
    )
}

/// A number column's values written out as [`column_as_labels`] writes them,
/// or `None` for a column that holds no numbers. The words a band over a
/// number column names its categories by, so a bar finds its band by the same
/// spelling the axis prints.
pub(crate) fn number_labels(col: &dyn Array) -> Option<Vec<Option<String>>> {
    use arrow::array::{
        Decimal128Array, Float32Array, Int16Array, Int32Array, Int64Array, Int8Array, UInt16Array,
        UInt32Array, UInt64Array, UInt8Array,
    };

    macro_rules! labels {
        ($arr_ty:ty, $label:expr) => {{
            let arr = col.as_any().downcast_ref::<$arr_ty>()?;
            Some(
                (0..arr.len())
                    .map(|i| {
                        if arr.is_null(i) {
                            None
                        } else {
                            $label(arr.value(i))
                        }
                    })
                    .collect(),
            )
        }};
    }
    fn whole<T: ToString>(v: T) -> Option<String> {
        Some(v.to_string())
    }

    match col.data_type() {
        DataType::Int8 => labels!(Int8Array, whole),
        DataType::Int16 => labels!(Int16Array, whole),
        DataType::Int32 => labels!(Int32Array, whole),
        DataType::Int64 => labels!(Int64Array, whole),
        DataType::UInt8 => labels!(UInt8Array, whole),
        DataType::UInt16 => labels!(UInt16Array, whole),
        DataType::UInt32 => labels!(UInt32Array, whole),
        DataType::UInt64 => labels!(UInt64Array, whole),
        DataType::Float64 => labels!(Float64Array, |v: f64| {
            v.is_finite().then(|| {
                if v == 0.0 {
                    "0".to_string()
                } else {
                    v.to_string()
                }
            })
        }),
        DataType::Float32 => labels!(Float32Array, |v: f32| {
            v.is_finite().then(|| {
                if v == 0.0 {
                    "0".to_string()
                } else {
                    v.to_string()
                }
            })
        }),
        DataType::Decimal128(..) => {
            let arr = col.as_any().downcast_ref::<Decimal128Array>()?;
            Some(
                (0..arr.len())
                    .map(|i| (!arr.is_null(i)).then(|| arr.value_as_string(i)))
                    .collect(),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap, AGGREGATE_LABEL_COL};
    use crate::scale::infer_scales;

    use super::super::count_scene_glyphs;
    use super::{column_as_labels, printed, summary_label, MarkRenderer, TextRenderer};

    // --- mark breadth: text labels ---

    #[test]
    fn text_renderer_draws_a_glyph_per_character() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("label", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
                Arc::new(StringArray::from(vec!["AB", "CDE"])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Text, "label".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        TextRenderer.render(&mut scene, &batch, &cm, &scales, None);
        // "AB" + "CDE" = 5 glyphs. Glyphs encode into resources, not n_paths.
        assert_eq!(
            count_scene_glyphs(&scene),
            5,
            "one glyph per label character"
        );
    }

    #[test]
    fn a_figure_worked_out_is_rounded_to_what_a_reader_can_use() {
        for (figure, said) in [
            (3.669_266_770_670_8, "3.67"),
            (641.0, "641"),
            (2352.449, "2352"),
            (1_234_567.8, "1234568"),
            (12.0, "12"),
            (-0.001_234_5, "-0.00123"),
            (0.0, "0"),
            (-0.0, "0"),
        ] {
            assert_eq!(summary_label(figure).as_deref(), Some(said), "{figure}");
        }
        assert_eq!(summary_label(f64::NAN), None);
        assert_eq!(summary_label(f64::INFINITY), None);
    }

    #[test]
    fn a_summary_that_is_a_date_or_a_word_is_printed_as_it_is() {
        use arrow::array::{Date32Array, Decimal128Array};
        let label_of = |values: Arc<dyn arrow::array::Array>| {
            let field = Field::new(AGGREGATE_LABEL_COL, values.data_type().clone(), false);
            let batch = RecordBatch::try_new(Arc::new(Schema::new(vec![field])), vec![values]);
            printed(&batch.unwrap(), AGGREGATE_LABEL_COL).map(|mut all| all.remove(0))
        };
        let said = |s: &str| Some(Some(s.to_string()));
        assert_eq!(
            label_of(Arc::new(Date32Array::from(vec![19_723]))),
            said("2024-01-01")
        );
        assert_eq!(
            label_of(Arc::new(StringArray::from(vec!["Oslo"]))),
            said("Oslo")
        );
        assert_eq!(
            label_of(Arc::new(Float64Array::from(vec![3.669_266]))),
            said("3.67")
        );
        let price = Decimal128Array::from(vec![1_210]).with_precision_and_scale(10, 2);
        assert_eq!(label_of(Arc::new(price.unwrap())), said("12.1"));
        // A timestamp is not a number to a reader, summarised or not.
        let at = TimestampMicrosecondArray::from(vec![1_000_000]);
        assert_eq!(label_of(Arc::new(at)), None);
    }

    #[test]
    fn a_text_mark_labels_each_row_with_its_number_as_written() {
        use arrow::array::Int64Array;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("year", DataType::Int64, false),
            Field::new("paid", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                Arc::new(Int64Array::from(vec![2024, 7, -3])),
                Arc::new(Float64Array::from(vec![Some(67.85), Some(12.0), None])),
            ],
        )
        .unwrap();
        assert_eq!(
            column_as_labels(&batch, "year"),
            Some(vec![
                Some("2024".to_string()),
                Some("7".to_string()),
                Some("-3".to_string())
            ])
        );
        assert_eq!(
            column_as_labels(&batch, "paid"),
            Some(vec![
                Some("67.85".to_string()),
                Some("12".to_string()),
                None
            ])
        );

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Text, "year".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        TextRenderer.render(&mut scene, &batch, &cm, &scales, None);
        // "2024" + "7" + "-3": a number column draws as the strings above.
        assert_eq!(count_scene_glyphs(&scene), 7, "one glyph per character");
    }

    #[test]
    fn a_number_label_is_written_from_the_type_the_table_holds_it_in() {
        use arrow::array::{Decimal128Array, Float32Array, Int64Array};
        let schema = Arc::new(Schema::new(vec![
            Field::new("f32", DataType::Float32, false),
            Field::new("big", DataType::Int64, false),
            Field::new("f64", DataType::Float64, false),
            Field::new("dec", DataType::Decimal128(10, 2), false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float32Array::from(vec![67.85_f32, -0.0, f32::NAN])),
                Arc::new(Int64Array::from(vec![9_007_199_254_740_993, i64::MIN, 0])),
                Arc::new(Float64Array::from(vec![-0.0, 0.1 + 0.2, f64::INFINITY])),
                Arc::new(
                    Decimal128Array::from(vec![1210, -5, 0])
                        .with_precision_and_scale(10, 2)
                        .unwrap(),
                ),
            ],
        )
        .unwrap();
        let labels = |col| column_as_labels(&batch, col).expect("labels");
        let some = |v: &[&str]| v.iter().map(|s| Some((*s).to_string())).collect::<Vec<_>>();
        assert_eq!(
            labels("f32"),
            [Some("67.85".into()), Some("0".into()), None]
        );
        assert_eq!(
            labels("big"),
            some(&["9007199254740993", "-9223372036854775808", "0"])
        );
        assert_eq!(
            labels("f64"),
            [Some("0".into()), Some("0.30000000000000004".into()), None]
        );
        assert_eq!(labels("dec"), some(&["12.10", "-0.05", "0.00"]));

        // A scale of zero or below, and the widest value a DECIMAL holds.
        let wide = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("whole", DataType::Decimal128(38, 0), false),
                Field::new("hundreds", DataType::Decimal128(10, -2), false),
            ])),
            vec![
                Arc::new(
                    Decimal128Array::from(vec![42, -(10_i128.pow(38) - 1)])
                        .with_precision_and_scale(38, 0)
                        .unwrap(),
                ),
                Arc::new(
                    Decimal128Array::from(vec![42, 10_i128.pow(9)])
                        .with_precision_and_scale(10, -2)
                        .unwrap(),
                ),
            ],
        )
        .unwrap();
        let wide_labels = |col| column_as_labels(&wide, col).expect("labels");
        assert_eq!(
            wide_labels("whole"),
            some(&["42", "-99999999999999999999999999999999999999"])
        );
        assert_eq!(wide_labels("hundreds"), some(&["4200", "100000000000"]));
    }

    #[test]
    fn a_text_mark_does_not_label_a_timestamp_with_its_microseconds() {
        let schema = Arc::new(Schema::new(vec![Field::new(
            "at",
            DataType::Timestamp(TimeUnit::Microsecond, None),
            false,
        )]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(TimestampMicrosecondArray::from(vec![1_000_000]))],
        )
        .unwrap();
        assert_eq!(column_as_labels(&batch, "at"), None);
    }
}
