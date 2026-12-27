//! `image`: a picture at each row's place, sized, cropped, turned and clipped
//! as Observable Plot does it.
//!
//! This crate draws pictures and reads none. What `src` names is read and
//! decoded by whoever builds the plot, and handed over as [`Pictures`].

use std::collections::HashMap;
use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, Circle, Rect, Shape, Stroke};
use peniko::{Blob, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::dot::fit_to_frame;
use super::specialist::{places, RowShape};
use super::{
    apply_highlight, column_as_f64, column_as_string, HighlightState, MarkOpacity, MarkRenderer,
};

/// The longest side a picture is kept at. Every picture on a page shares one
/// texture 8,192 pixels square, and one too large for what is left of it is not
/// drawn.
const LONGEST_KEPT: u32 = 2_048;

/// One decoded picture, with a copy at half the size, a quarter, and so on: a
/// picture is drawn from the copy nearest the size it is drawn at, so a large
/// photograph stays smooth when it is drawn small and takes little of the
/// texture the page's pictures share.
#[derive(Debug, Clone)]
pub struct Picture {
    width: f64,
    height: f64,
    /// Largest first.
    copies: Vec<ImageData>,
}

impl Picture {
    /// A picture `width` by `height` pixels, four bytes to a pixel: red, green,
    /// blue and how solid it is. `None` when `rgba` is not that many bytes, or
    /// is empty.
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if rgba.is_empty() || u64::from(width) * u64::from(height) * 4 != rgba.len() as u64 {
            return None;
        }
        let mut copies = Vec::new();
        let (mut w, mut h, mut bytes) = (width, height, rgba);
        loop {
            let next = (w.max(h) > 16).then(|| halve(w, h, &bytes));
            if w.max(h) <= LONGEST_KEPT {
                copies.push(ImageData {
                    data: Blob::from(bytes),
                    format: ImageFormat::Rgba8,
                    alpha_type: ImageAlphaType::Alpha,
                    width: w,
                    height: h,
                });
            }
            let Some(half) = next else { break };
            (w, h, bytes) = half;
        }
        Some(Self {
            width: f64::from(width),
            height: f64::from(height),
            copies,
        })
    }

    /// The bytes of the largest copy kept.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        self.copies[0].data.data()
    }

    /// The smallest copy with two pixels or more for each one drawn, which is
    /// what a high-density screen shows.
    fn copy_for(&self, width: f64, height: f64) -> &ImageData {
        self.copies
            .iter()
            .rev()
            .find(|c| f64::from(c.width) >= width * 2.0 && f64::from(c.height) >= height * 2.0)
            .unwrap_or(&self.copies[0])
    }
}

/// `rgba` at half the size, each pixel the mean of the four it covers, weighed
/// by how solid each is so a clear one lends no colour.
fn halve(width: u32, height: u32, rgba: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    let mut half = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0_u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(width - 1), (y * 2 + dy).min(height - 1));
                let at = (sy as usize * width as usize + sx as usize) * 4;
                let alpha = u32::from(rgba[at + 3]);
                for c in 0..3 {
                    sum[c] += u32::from(rgba[at + c]) * alpha;
                }
                sum[3] += alpha;
            }
            let solid = sum[3].max(1);
            half.extend([0, 1, 2].map(|c| ((sum[c] + solid / 2) / solid) as u8));
            half.push(((sum[3] + 2) / 4) as u8);
        }
    }
    (w, h, half)
}

/// Decoded pictures, by the `src` that names each.
#[derive(Debug, Clone, Default)]
pub struct Pictures {
    held: HashMap<String, Option<Arc<Picture>>>,
}

impl Pictures {
    /// Keep what `src` names, `None` when it could not be read.
    pub fn insert(&mut self, src: impl Into<String>, picture: Option<Picture>) {
        self.held.insert(src.into(), picture.map(Arc::new));
    }

    /// Forget what `src` names.
    pub fn remove(&mut self, src: &str) {
        self.held.remove(src);
    }

    /// Whether `src` has been looked for, read or not.
    #[must_use]
    pub fn has(&self, src: &str) -> bool {
        self.held.contains_key(src)
    }

    /// The picture `src` names, once it has been read.
    #[must_use]
    pub fn get(&self, src: &str) -> Option<&Picture> {
        self.held.get(src)?.as_deref()
    }
}

/// Whether a constant `src` is an address and not a column's name, as Plot tells
/// them apart: a path (`./a.png`, `/a.png`) or one that starts with `blob:`,
/// `data:`, `file:`, `http:` or `https:`.
#[must_use]
pub fn is_picture_address(src: &str) -> bool {
    if src.trim_start_matches('.').starts_with('/') {
        return true;
    }
    src.split_once(':').is_some_and(|(scheme, _)| {
        ["blob", "data", "file", "http", "https"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
    })
}

/// The `src` of each row of `batch`, or of all of them when the file writes one
/// address. Empty for a mark that writes neither.
#[must_use]
pub fn picture_sources(batch: &RecordBatch, channel_map: &ChannelMap) -> Vec<Option<String>> {
    match channel_map.specialist().text("src") {
        Some(src) if is_picture_address(src) => vec![Some(src.to_string()); batch.num_rows()],
        Some(column) => column_as_string(batch, column).unwrap_or_default(),
        None => Vec::new(),
    }
}

/// How a picture is fitted to its box: the wire form of SVG's
/// `preserveAspectRatio`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// Where the picture sits across and down the room left over, from 0 to 1.
    align: Option<(f64, f64)>,
    /// Whether it covers the box and is cut to it, and not shown whole inside.
    slice: bool,
}

impl Fit {
    /// Read `preserveAspectRatio`: `xMidYMid` with the picture whole when it is
    /// absent or not one SVG knows.
    #[must_use]
    pub fn of(written: Option<&str>) -> Self {
        let whole = Self {
            align: Some((0.5, 0.5)),
            slice: false,
        };
        let Some(written) = written else {
            return whole;
        };
        let mut words = written.split_whitespace();
        let align = words.next().unwrap_or_default();
        if align == "none" {
            return Self {
                align: None,
                slice: false,
            };
        }
        let part = |axis: &str| {
            let at = align.find(axis)? + axis.len();
            match align.get(at..at + 3)? {
                "Min" => Some(0.0),
                "Mid" => Some(0.5),
                "Max" => Some(1.0),
                _ => None,
            }
        };
        match (align.len(), part("x"), part("Y")) {
            (8, Some(x), Some(y)) => Self {
                align: Some((x, y)),
                slice: words.next() == Some("slice"),
            },
            _ => whole,
        }
    }

    /// Where a picture `width` by `height` lands when fitted to `into`.
    #[must_use]
    pub fn place(self, width: f64, height: f64, into: Rect) -> Rect {
        let Some((ax, ay)) = self.align else {
            return into;
        };
        let (kx, ky) = (into.width() / width, into.height() / height);
        let k = if self.slice { kx.max(ky) } else { kx.min(ky) };
        let (w, h) = (width * k, height * k);
        let (x, y) = (
            into.x0 + (into.width() - w) * ax,
            into.y0 + (into.height() - h) * ay,
        );
        Rect::new(x, y, x + w, y + h)
    }
}

/// The box a picture is drawn in, for each row.
struct Size {
    width: Extent,
    height: Extent,
    /// The radius of the circle it is cut to.
    radius: Extent,
}

/// One length, in pixels.
enum Extent {
    Absent,
    Constant(f64),
    Rows(Vec<Option<f64>>),
}

impl Extent {
    fn at(&self, row: usize) -> Option<f64> {
        match self {
            Self::Absent => None,
            Self::Constant(v) => Some(*v),
            Self::Rows(rows) => rows.get(row).copied().flatten(),
        }
    }
}

impl Size {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap, scales: &ScaleSet) -> Self {
        let options = channel_map.specialist();
        let written = |key: &str| match (options.number(key), options.text(key)) {
            (Some(v), _) => Extent::Constant(v),
            (None, Some(column)) => Extent::Rows(
                column_as_f64(batch, column).unwrap_or_else(|| vec![None; batch.num_rows()]),
            ),
            (None, None) => Extent::Absent,
        };
        let radius = match (channel_map.literal(Channel::R), channel_map.get(Channel::R)) {
            (Some(r), _) => Extent::Constant(r),
            (None, Some(column)) => Extent::Rows(
                match (column_as_f64(batch, column), scales.get(Channel::R)) {
                    (Some(values), Some(scale)) => values
                        .into_iter()
                        .map(|v| v.map(|v| scale.map_f64(v)))
                        .collect(),
                    _ => vec![None; batch.num_rows()],
                },
            ),
            (None, None) => Extent::Absent,
        };
        Self {
            width: written("width"),
            height: written("height"),
            radius,
        }
    }

    /// The width, height and radius of `row`, or `None` when one the file writes
    /// has no positive value there. Plot draws a picture 16 pixels square that
    /// is given no size, square when it is given one side, and as wide as its
    /// circle when it is given a radius.
    fn at(&self, row: usize) -> Option<(f64, f64, Option<f64>)> {
        let positive = |extent: &Extent| match extent {
            Extent::Absent => Some(None),
            other => other
                .at(row)
                .filter(|v| *v > 0.0 && v.is_finite())
                .map(Some),
        };
        let radius = positive(&self.radius)?;
        let (width, height) = (positive(&self.width)?, positive(&self.height)?);
        let side = || radius.map_or(16.0, |r| r * 2.0);
        Some((
            width.or(height).unwrap_or_else(side),
            height.or(width).unwrap_or_else(side),
            radius,
        ))
    }
}

/// Draws a picture at each row's place.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImageRenderer;

impl MarkRenderer for ImageRenderer {
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        _batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        fit_to_frame(scales, channel_map, x_range, y_range);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let options = channel_map.specialist();
        let Some(pictures) = options.pictures() else {
            return;
        };
        let fit = Fit::of(options.text("preserveAspectRatio"));
        let quality = match options.text("imageRendering") {
            Some("pixelated" | "crisp-edges" | "-moz-crisp-edges" | "optimizeSpeed") => {
                ImageQuality::Low
            }
            _ => ImageQuality::Medium,
        };
        let opacity = MarkOpacity::of(channel_map, batch);
        let paint = Paint::of(channel_map, batch, Stroke::default());
        for shown_at in placed_pictures(pictures, batch, channel_map, scales) {
            let PlacedPicture {
                row,
                picture,
                into,
                radius,
                turned,
            } = shown_at;
            let (x, y) = (into.center().x, into.center().y);
            let drawn = fit.place(picture.width, picture.height, into);
            let shown = apply_highlight(opacity.apply(peniko::Color::BLACK, row), row, highlight);
            let alpha = shown.components[3];
            if alpha <= 0.0 {
                continue;
            }
            let layer = paint.begin_layer(scene, turned.transform_rect_bbox(into));
            let turned = paint.place() * turned;
            // Plot's `clip-path: circle(r)` is measured from the picture's box,
            // so a circle wider than the box leaves the box's own corners.
            let clip = match radius {
                Some(r) => Circle::new((x, y), r).to_path(0.05),
                None => into.to_path(0.1),
            };
            scene.push_clip_layer(Fill::NonZero, turned, &clip);
            let cut = radius.is_some() && fit.slice;
            if cut {
                scene.push_clip_layer(Fill::NonZero, turned, &into);
            }
            let copy = match quality {
                ImageQuality::Low => &picture.copies[0],
                _ => picture.copy_for(drawn.width(), drawn.height()),
            };
            let brush = ImageBrush::new(copy.clone())
                .with_quality(quality)
                .with_alpha(alpha);
            scene.draw_image(
                &brush,
                turned
                    * Affine::translate((drawn.x0, drawn.y0))
                    * Affine::scale_non_uniform(
                        drawn.width() / f64::from(copy.width),
                        drawn.height() / f64::from(copy.height),
                    ),
            );
            if cut {
                scene.pop_layer();
            }
            scene.pop_layer();
            Paint::end_picture(scene, layer);
        }
    }
}

/// A row's picture that has been read, and the box it is drawn in.
struct PlacedPicture<'a> {
    row: usize,
    picture: &'a Picture,
    into: Rect,
    /// The radius of the circle it is cut to.
    radius: Option<f64>,
    turned: Affine,
}

fn placed_pictures<'a>(
    pictures: &'a Pictures,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<PlacedPicture<'a>> {
    let sources = picture_sources(batch, channel_map);
    let size = Size::of(batch, channel_map, scales);
    let turn = channel_map.specialist().numbers("rotate", batch);
    places(batch, channel_map, scales)
        .into_iter()
        .enumerate()
        .filter_map(|(row, place)| {
            let (place, (width, height, radius)) = (place?, size.at(row)?);
            let picture = pictures.get(sources.get(row)?.as_deref()?)?;
            let degrees = turn.as_ref().map_or(Some(0.0), |turn| turn.at(row))?;
            Some(PlacedPicture {
                row,
                picture,
                into: Rect::from_center_size(place, (width, height)),
                radius,
                turned: Affine::rotate_about(degrees.to_radians(), place),
            })
        })
        .collect()
}

/// The box of each picture drawn, or the circle it is cut to.
pub(super) fn picture_shapes(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<RowShape>> {
    let pictures = channel_map.specialist().pictures()?;
    let shape = |p: PlacedPicture<'_>| RowShape {
        row: p.row,
        path: match p.radius {
            Some(r) => Circle::new(p.into.center(), r).to_path(0.05),
            None => p.into.to_path(0.1),
        },
        at: p.turned,
    };
    Some(
        placed_pictures(pictures, batch, channel_map, scales)
            .into_iter()
            .map(shape)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::{is_picture_address, Extent, Fit, Picture, Size};
    use kurbo::Rect;

    /// SVG's own rule, over a picture twice as wide as it is high in a square.
    #[test]
    fn a_picture_is_fitted_as_svg_fits_one() {
        let into = Rect::new(10.0, 10.0, 50.0, 50.0);
        let place = |written| Fit::of(written).place(200.0, 100.0, into);
        assert_eq!(place(None), Rect::new(10.0, 20.0, 50.0, 40.0));
        assert_eq!(place(Some("xMidYMin")), Rect::new(10.0, 10.0, 50.0, 30.0));
        assert_eq!(
            place(Some("xMaxYMax meet")),
            Rect::new(10.0, 30.0, 50.0, 50.0)
        );
        assert_eq!(
            place(Some("xMidYMin slice")),
            Rect::new(-10.0, 10.0, 70.0, 50.0)
        );
        assert_eq!(place(Some("none")), into);
        assert_eq!(place(Some("centre")), place(None), "a word SVG has not");
    }

    #[test]
    fn an_address_is_told_from_a_columns_name() {
        for address in [
            "./a.png",
            "../a.png",
            "/a.png",
            "https://example.com/a.png",
            "DATA:image/png;base64,",
        ] {
            assert!(is_picture_address(address), "{address}");
        }
        for column in ["Portrait URL", "a.png", "ratio: x"] {
            assert!(!is_picture_address(column), "{column}");
        }
    }

    /// Plot's `image`: 16 pixels square with no size written, square with one,
    /// and as wide as its circle with a radius.
    #[test]
    fn a_picture_takes_plots_size() {
        use Extent::{Absent, Constant, Rows};
        let size = |width, height, radius| {
            let size = Size {
                width,
                height,
                radius,
            };
            size.at(0)
        };
        assert_eq!(size(Absent, Absent, Absent), Some((16.0, 16.0, None)));
        assert_eq!(
            size(Constant(40.0), Absent, Absent),
            Some((40.0, 40.0, None))
        );
        assert_eq!(
            size(Absent, Constant(30.0), Absent),
            Some((30.0, 30.0, None))
        );
        let round = size(Absent, Absent, Rows(vec![Some(20.0)]));
        assert_eq!(round, Some((40.0, 40.0, Some(20.0))));
        assert_eq!(size(Absent, Absent, Constant(0.0)), None);
        assert_eq!(size(Rows(vec![None]), Absent, Absent), None);
    }

    #[test]
    fn bytes_of_the_wrong_length_are_no_picture() {
        assert!(Picture::new(2, 1, vec![0; 8]).is_some());
        assert!(Picture::new(2, 1, vec![0; 7]).is_none());
        assert!(Picture::new(0, 1, Vec::new()).is_none());
    }

    #[test]
    fn a_large_picture_is_drawn_from_a_copy_near_its_drawn_size() {
        let picture = Picture::new(4096, 1024, vec![255; 4096 * 1024 * 4]).expect("whole");
        let side = |width, height| picture.copy_for(width, height).width;
        assert_eq!(side(40.0, 10.0), 128);
        assert_eq!(side(64.0, 16.0), 128);
        assert_eq!(side(65.0, 16.0), 256);
        assert_eq!(side(4000.0, 1000.0), 2048, "the largest that is kept");
    }

    #[test]
    fn a_clear_pixel_lends_no_colour_to_a_smaller_copy() {
        let clear_green = [0, 255, 0, 0];
        let red = [200, 0, 0, 255];
        let rgba = [red, clear_green, red, clear_green].concat();
        assert_eq!(super::halve(2, 2, &rgba), (1, 1, vec![200, 0, 0, 128]));
    }
}
