//! **A chart handed over as a picture**: the plot under the pointer, drawn as
//! the headless export draws it, copied to the clipboard or saved as a PNG.
//!
//! The picture is [`render_export`]'s, the one `brightfield export png` writes:
//! the Vello scene with each legend drawn where the window draws it. Hover
//! chrome — the crosshair, the readout, the focus ring, the shelf band — is the
//! window's egui layer over the raster and is not in the scene, so it is absent
//! from the picture by construction rather than by being hidden first.
//!
//! A page with several plots is drawn whole and cut to the one plot asked for,
//! with the band its legend stands in beside or under it ([`plot_extent`]). The
//! cut is of the drawn picture rather than a second composition at another
//! size, so what is handed over is what the tile shows, at [`PICTURE_SCALE`].

use std::path::{Path, PathBuf};

use brightfield_spec::layout::Rect;

use crate::capture::{render_export, DEFAULT_SCALE};
use crate::pipeline::Composed;

/// Device pixels per logical point in a picture the window hands over: the
/// headless export's own default, so a picture copied from the window and one
/// written by `brightfield export png` are the same size.
pub const PICTURE_SCALE: f32 = DEFAULT_SCALE;

/// The region of the page plot `plot` takes, on the page plane: its own box,
/// joined with the band its legend is drawn in at its right or under it. `None`
/// for an index the composition has no plot at.
#[must_use]
pub fn plot_extent(composed: &Composed, plot: usize) -> Option<Rect> {
    let handle = composed.plots.get(plot)?;
    let mut extent = handle.rect;
    for band in [handle.legend_right, handle.legend_below]
        .into_iter()
        .flatten()
    {
        let right = (extent.x + extent.width).max(band.x + band.width);
        let bottom = (extent.y + extent.height).max(band.y + band.height);
        extent.x = extent.x.min(band.x);
        extent.y = extent.y.min(band.y);
        extent.width = right - extent.x;
        extent.height = bottom - extent.y;
    }
    Some(extent)
}

/// The empty space a map's picture keeps between its rows of ink, in logical
/// points, where the box it was drawn in left more.
pub const MAP_PICTURE_GAP: f32 = 12.0;

/// Draw plot `plot` of `composed` as a picture at `scale` device pixels per
/// logical point: the export of the whole page, cut to [`plot_extent`].
///
/// A map keeps its shape, so in a box taller than it needs, such as a portrait
/// pane beside the grid, it is drawn centred with empty space above and below
/// it. Its picture closes that space up to [`MAP_PICTURE_GAP`]
/// ([`close_up_blank_rows`]), leaving the rows the map itself spans
/// ([`crate::legend::map_span`]) whole, so what is handed over is the title,
/// the map and its legend rather than a tall strip that is mostly empty.
///
/// # Errors
/// Returns a message when the composition has no such plot, or on GPU failure.
pub fn render_plot(
    composed: &Composed,
    plot: usize,
    scale: f32,
) -> Result<image::RgbaImage, String> {
    let extent =
        plot_extent(composed, plot).ok_or_else(|| "there is no chart to draw".to_owned())?;
    let page = render_export(composed, scale)?;
    let s = f64::from(scale);
    let (w, h) = page.dimensions();
    let x0 = ((extent.x * s).round().max(0.0) as u32).min(w);
    let y0 = ((extent.y * s).round().max(0.0) as u32).min(h);
    let x1 = (((extent.x + extent.width) * s).round().max(0.0) as u32).min(w);
    let y1 = (((extent.y + extent.height) * s).round().max(0.0) as u32).min(h);
    if x1 <= x0 || y1 <= y0 {
        return Err("the chart has no area to draw".to_owned());
    }
    let picture = image::imageops::crop_imm(&page, x0, y0, x1 - x0, y1 - y0).to_image();
    let handle = &composed.plots[plot];
    let Some((top, bottom)) = crate::legend::map_span(&handle.scales) else {
        return Ok(picture);
    };
    let row = |y: f64| (((handle.rect.y + y) * s).round() - f64::from(y0)).max(0.0) as u32;
    let gap = (MAP_PICTURE_GAP * scale).round() as u32;
    Ok(close_up_blank_rows(&picture, row(top)..row(bottom), gap))
}

/// `picture` with each run of empty rows outside `keep` taller than `gap`
/// closed up to `gap`: a row is empty when every pixel in it is the colour of
/// the picture's top-left corner, the page's background. The rows in `keep`
/// are left as they are, empty or not, so the space inside a map, such as the
/// sea between two coasts, is never closed.
#[must_use]
pub fn close_up_blank_rows(
    picture: &image::RgbaImage,
    keep: std::ops::Range<u32>,
    gap: u32,
) -> image::RgbaImage {
    let (w, h) = picture.dimensions();
    if w == 0 || h == 0 {
        return picture.clone();
    }
    let ground = *picture.get_pixel(0, 0);
    let near = |p: &image::Rgba<u8>| {
        p.0.iter()
            .zip(ground.0.iter())
            .all(|(a, b)| a.abs_diff(*b) <= 2)
    };
    let blank = |y: u32| (0..w).all(|x| near(picture.get_pixel(x, y)));
    let mut rows: Vec<u32> = Vec::with_capacity(h as usize);
    let mut run = 0;
    for y in 0..h {
        if keep.contains(&y) || !blank(y) {
            run = 0;
            rows.push(y);
        } else {
            run += 1;
            if run <= gap {
                rows.push(y);
            }
        }
    }
    let mut out = image::RgbaImage::new(w, rows.len() as u32);
    for (to, &from) in rows.iter().enumerate() {
        for x in 0..w {
            out.put_pixel(x, to as u32, *picture.get_pixel(x, from));
        }
    }
    out
}

/// The picture as egui hands it to the clipboard.
#[must_use]
pub fn clipboard_image(picture: &image::RgbaImage) -> egui::ColorImage {
    let (w, h) = picture.dimensions();
    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], picture.as_raw())
}

/// The name a saved picture is offered under, without its extension: `base`,
/// made safe for a file name, and the plot's place on the page when the page
/// has more than one.
#[must_use]
pub fn file_stem(base: &str, plot: usize, plots: usize) -> String {
    let mut stem = String::new();
    for c in base.trim().chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            stem.extend(c.to_lowercase());
        } else if !stem.ends_with('-') && !stem.is_empty() {
            stem.push('-');
        }
    }
    let stem = stem.trim_end_matches('-');
    let stem = if stem.is_empty() { "chart" } else { stem };
    if plots > 1 {
        format!("{stem}-{}", plot + 1)
    } else {
        stem.to_owned()
    }
}

/// Where a Protocol's exported pictures go: `exports/` in its folder, where
/// `brightfield export png` writes them.
#[must_use]
pub fn exports_dir(protocol_dir: &Path) -> PathBuf {
    protocol_dir.join("exports")
}

/// Ask where to save a file, blocking until the user chooses or cancels;
/// `None` when they cancel. Offers `name` in `dir`, or in the nearest folder
/// above it that exists: nothing is made until a path is chosen, so a
/// cancelled dialog leaves no empty `exports/` behind.
///
/// The one call here no headless test drives, as `data_file::pick` is the one
/// in its module: the window raises it where `dialogs_allowed` says a person
/// is in front of it.
#[must_use]
pub fn ask_save_file(
    dir: Option<&Path>,
    name: &str,
    title: &str,
    filter_label: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(filter_label, extensions)
        .set_file_name(name);
    if let Some(existing) = dir.and_then(|d| d.ancestors().find(|a| a.is_dir())) {
        dialog = dialog.set_directory(existing);
    }
    dialog.save_file()
}

/// Ask where to save a picture, blocking until the user chooses or cancels;
/// `None` when they cancel. Offers `name` in `dir`, or in the nearest folder
/// above it that exists: nothing is made until a path is chosen, so a
/// cancelled dialog leaves no empty `exports/` behind.
#[must_use]
pub fn ask_save_path(dir: Option<&Path>, name: &str) -> Option<PathBuf> {
    ask_save_file(
        dir,
        name,
        "Export chart as a picture",
        "PNG image",
        &["png"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture `rows` tall whose row `y` is ink where `inked(y)`, on white.
    fn striped(rows: u32, inked: impl Fn(u32) -> bool) -> image::RgbaImage {
        image::RgbaImage::from_fn(4, rows, |x, y| {
            if x == 1 && inked(y) {
                image::Rgba([20, 40, 200, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        })
    }

    #[test]
    fn empty_rows_outside_the_map_close_up_and_rows_inside_it_stay() {
        // Row 2 is a title; rows 20 to 29 are the map, with empty sea at 24
        // to 26; everything else is empty.
        let picture = striped(60, |y| {
            y == 2 || ((20..30).contains(&y) && !(24..27).contains(&y))
        });
        let closed = close_up_blank_rows(&picture, 20..30, 3);
        // 2 empty rows above the title, its row, 3 of the 17 empty below it,
        // the map's 10 whole, and 3 of the 30 empty under it.
        assert_eq!(closed.height(), 2 + 1 + 3 + 10 + 3);
        let inked: Vec<u32> = (0..closed.height())
            .filter(|&y| closed.get_pixel(1, y).0[2] == 200)
            .collect();
        assert_eq!(inked, [2, 6, 7, 8, 9, 13, 14, 15]);
        // A picture with no long empty runs is left as it was.
        let dense = striped(10, |y| y % 2 == 0);
        assert_eq!(close_up_blank_rows(&dense, 0..0, 3), dense);
    }

    #[test]
    fn a_file_stem_is_the_name_made_safe_and_numbered_on_a_page_of_several() {
        assert_eq!(file_stem("CO2 per capita", 0, 1), "co2-per-capita");
        assert_eq!(
            file_stem("Sales / region (2026)", 2, 3),
            "sales-region-2026-3"
        );
        assert_eq!(file_stem("  ", 0, 1), "chart");
        assert_eq!(file_stem("penguin_mass", 0, 2), "penguin_mass-1");
    }
}
