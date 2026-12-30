//! The front door's large view: a year of earthquakes on a world map, drawn
//! live from the dataset the earthquakes start ships.
//!
//! It is a chart and not a picture of one. A worker writes the bundled Parquet
//! to a temporary folder, queries it with DuckDB and composes the map for the
//! box the door has for it, so the window never waits on it. The window keeps
//! the composed scene and rasters it into a slot of its canvas host.
//!
//! The map is centred on the Pacific, where most of the earthquakes are, and
//! its degrees are the same size across and down. How much of the world it
//! shows follows from the box's shape, so a new box is a new composition.

use std::sync::mpsc;

use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_spec::layout::Rect as SpecRect;
use brightfield_workbench::{ItemId, PaneKey};
use meridian_design::semantic;

use crate::canvas::EguiCanvasHost;
use crate::design::Mode;
use crate::pipeline::{Composed, LiveDashboard};

/// The slot of the chart document's canvas host the map is rastered into.
const DOOR_MAP: ItemId = ItemId::new("front-door-map");

/// The bundled file of the earthquakes start the map reads.
const EARTHQUAKES_FILE: &str = "data/earthquakes_2025.parquet";

/// The longitude at the middle of the map, in degrees east.
const CENTRE_LONGITUDE: f64 = 155.0;

/// The latitudes the map shows, south and north, where its box is tall enough
/// for its width: from below the last of the Southern Ocean's ridges to the
/// top of Siberia.
const LATITUDES: (f64, f64) = (-66.0, 80.0);

/// The most of the world the map shows across, in degrees: once round.
const WHOLE_WORLD: f64 = 360.0;

/// The radius of the smallest earthquake's dot and of the largest's, in points.
const RADII: (f64, f64) = (1.2, 12.0);

/// What a chart drawn with no axes keeps clear round its marks, in points. The
/// map is composed this much larger than its box on each side and drawn
/// without it, so the land and the sea run to the edge of the sheet.
pub const BLEED: u32 = 4;

/// The smallest box a map is composed for, in points a side.
const MIN_SIDE: u32 = 48;

/// What a composition of the map answers: its box and its theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Want {
    width: u32,
    height: u32,
    mode: Mode,
}

/// A composition under way on a worker.
struct Pending {
    want: Want,
    answer: mpsc::Receiver<Result<Composed, String>>,
}

/// A composed map, with its raster once one has been made.
struct Drawn {
    want: Want,
    composed: Composed,
    /// The device pixels to a point the raster was made at, and its texture.
    raster: Option<(f32, egui::TextureId)>,
}

/// The front door's map: the one composed last, and the one on its way.
#[derive(Default)]
pub struct DoorMap {
    pending: Option<Pending>,
    drawn: Option<Drawn>,
    /// Set once a composition has failed. The door then keeps the start's
    /// committed picture rather than trying again on every frame.
    failed: bool,
}

impl DoorMap {
    /// The slots of the canvas host this map holds a texture in.
    pub(crate) fn raster_keys(&self) -> impl Iterator<Item = PaneKey> {
        self.drawn
            .as_ref()
            .and_then(|drawn| drawn.raster)
            .map(|_| PaneKey::new(DOOR_MAP))
            .into_iter()
    }

    /// Whether a map is being composed.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the map could not be composed, so the door draws the start's
    /// committed picture in its place.
    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    /// The box the map drawn last was composed for, in points, or `None`
    /// before the first map lands.
    #[must_use]
    pub fn size(&self) -> Option<(u32, u32)> {
        self.drawn.as_ref().map(|d| (d.want.width, d.want.height))
    }

    /// Forget the raster, whose slot the canvas host frees on a frame that
    /// draws no door. The composed scene is kept, so the door draws its map at
    /// once when it is shown again.
    ///
    /// A composition under way is let go: nothing polls for it while no door is
    /// drawn, and the door asks again if it still needs one.
    pub(crate) fn hide(&mut self) {
        self.pending = None;
        if let Some(drawn) = self.drawn.as_mut() {
            drawn.raster = None;
        }
    }

    /// The map's texture and the part of it to draw for a box of `size` points,
    /// starting a composition when the one it has is for another box or theme. `None`
    /// while the first is on its way, after one has failed, and in a window
    /// with no canvas host.
    pub(crate) fn texture(
        &mut self,
        ctx: &egui::Context,
        host: Option<&mut EguiCanvasHost>,
        size: egui::Vec2,
        mode: Mode,
    ) -> Option<(egui::TextureId, egui::Rect)> {
        let host = host?;
        let want = Want {
            width: (size.x.floor() as u32).max(MIN_SIDE),
            height: (size.y.floor() as u32).max(MIN_SIDE),
            mode,
        };
        self.poll();
        if self.pending.is_none()
            && !self.failed
            && self.drawn.as_ref().is_none_or(|drawn| drawn.want != want)
        {
            self.pending = Some(compose_on_worker(ctx, want));
        }
        // A map of the other theme is not drawn while this one's is on its way.
        let drawn = self.drawn.as_mut().filter(|d| d.want.mode == mode)?;
        let ppp = ctx.pixels_per_point();
        let id = match drawn.raster {
            Some((at, id)) if at == ppp => id,
            _ => {
                let id = raster(host, &drawn.composed, ppp, mode);
                drawn.raster = Some((ppp, id));
                id
            }
        };
        let box_ = egui::vec2(drawn.want.width as f32, drawn.want.height as f32);
        let whole = box_ + egui::Vec2::splat(2.0 * BLEED as f32);
        let part = covering(box_, size);
        let within = |at: egui::Pos2| {
            ((at.to_vec2() * box_ + egui::Vec2::splat(BLEED as f32)) / whole).to_pos2()
        };
        Some((
            id,
            egui::Rect::from_min_max(within(part.min), within(part.max)),
        ))
    }

    /// Take the composition a worker has finished.
    fn poll(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let answer = match pending.answer.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Disconnected) => Err("its worker stopped".to_string()),
        };
        let want = pending.want;
        self.pending = None;
        match answer {
            Ok(composed) => {
                self.drawn = Some(Drawn {
                    want,
                    composed,
                    raster: None,
                });
            }
            Err(why) => {
                eprintln!("warning: could not draw the front door's map: {why}");
                self.failed = true;
            }
        }
    }
}

/// The part of a picture `have` points in size that covers a box of `want`
/// points without stretching, as a texture's own coordinates. It is the whole
/// picture whenever the two are one shape.
pub(crate) fn covering(have: egui::Vec2, want: egui::Vec2) -> egui::Rect {
    let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if have.min_elem() <= 0.0 || want.min_elem() <= 0.0 {
        return whole;
    }
    let scale = (want.x / have.x).max(want.y / have.y);
    egui::Rect::from_center_size(
        whole.center(),
        egui::vec2(want.x / (have.x * scale), want.y / (have.y * scale)),
    )
}

/// Raster `composed` into the map's slot at `ppp` device pixels to a point.
fn raster(host: &mut EguiCanvasHost, composed: &Composed, ppp: f32, mode: Mode) -> egui::TextureId {
    let size = PixelSize {
        width: ((composed.width as f32) * ppp).round().max(1.0) as u32,
        height: ((composed.height as f32) * ppp).round().max(1.0) as u32,
    };
    let base = Color::from_token(semantic(mode.is_dark()).surfaces.raised);
    let mut scaled = vello::Scene::new();
    scaled.append(&composed.scene, Some(kurbo::Affine::scale(f64::from(ppp))));
    host.present_keyed(PaneKey::new(DOOR_MAP), &scaled, size, base)
}

/// Compose the map `want` asks for on a worker of its own, waking the window
/// when it ends, whether it lands or not.
fn compose_on_worker(ctx: &egui::Context, want: Want) -> Pending {
    struct Wake(egui::Context);
    impl Drop for Wake {
        fn drop(&mut self) {
            self.0.request_repaint();
        }
    }
    let (send, answer) = mpsc::channel();
    let wake = Wake(ctx.clone());
    // A thread that cannot be started drops `send`, which reads as a failure.
    let _ = std::thread::Builder::new()
        .name("front-door-map".to_string())
        .stack_size(crate::window::WORKER_STACK_BYTES)
        .spawn(move || {
            let _wake = wake;
            let _ = send.send(compose(want.width, want.height, want.mode));
        });
    Pending { want, answer }
}

/// The map composed for a box of `width` by `height` points in `mode`'s inks,
/// queried now from the earthquakes this build carries, with [`BLEED`] more on
/// each side.
///
/// # Errors
///
/// When the bundled files cannot be written to a temporary folder, or the
/// engine refuses the map's spec.
pub fn compose(width: u32, height: u32, mode: Mode) -> Result<Composed, String> {
    let earthquakes = crate::starts::find(crate::starts::USGS_EARTHQUAKES)
        .and_then(|start| start.protocol.as_ref())
        .and_then(|shipped| {
            shipped
                .files
                .iter()
                .find(|(path, _)| *path == EARTHQUAKES_FILE)
        })
        .map(|(_, bytes)| *bytes)
        .ok_or("this build carries no earthquakes")?;
    let dir = tempfile::Builder::new()
        .prefix("brightfield-front-door-")
        .tempdir()
        .map_err(|e| format!("a temporary folder: {e}"))?;
    let quakes = dir.path().join("earthquakes.parquet");
    std::fs::write(&quakes, earthquakes).map_err(|e| format!("{}: {e}", quakes.display()))?;
    let countries =
        crate::boundaries::bundled_backdrop_copy().ok_or("the country outlines were not read")?;
    let spec = spec(width, height, &quakes, &countries);
    let mut live = LiveDashboard::load_str(&spec, None)?;
    let _ = live.set_mode(mode);
    let _ = live.set_viewport(SpecRect::new(
        0.0,
        0.0,
        f64::from(width + 2 * BLEED),
        f64::from(height + 2 * BLEED),
    ));
    let _ = live.set_plot_placements(Some(crate::pipeline::mini_hero_placements(1)));
    live.present()
}

/// The degrees a box of `width` by `height` points shows: longitudes west and
/// east, then latitudes south and north, a degree the same size both ways.
fn degrees_shown(width: u32, height: u32) -> ((f64, f64), (f64, f64)) {
    let (south, north) = LATITUDES;
    let shape = f64::from(width.max(1)) / f64::from(height.max(1));
    let across = ((north - south) * shape).min(WHOLE_WORLD);
    let down = across / shape;
    let middle = (south + north) / 2.0;
    (
        (
            CENTRE_LONGITUDE - across / 2.0,
            CENTRE_LONGITUDE + across / 2.0,
        ),
        (middle - down / 2.0, middle + down / 2.0),
    )
}

/// The map's spec over the two files, for a box of `width` by `height` points.
///
/// The countries are drawn twice, the second time one turn further east, so
/// the Americas stand to the right of the Pacific. The colour runs over the
/// square root of the depth, since most earthquakes are within the first
/// tenth of the deepest one's.
fn spec(width: u32, height: u32, quakes: &std::path::Path, countries: &std::path::Path) -> String {
    let ((west, east), (south, north)) = degrees_shown(width, height);
    let quakes = quoted(quakes);
    let countries = quoted(countries);
    let (smallest, largest) = RADII;
    let (width, height) = (width + 2 * BLEED, height + 2 * BLEED);
    format!(
        r##"data:
  countries:
    query: |
      SELECT geom FROM read_parquet('{countries}')
      UNION ALL
      SELECT array_to_string(list_transform(string_split(geom, '['), lambda part:
        CASE WHEN regexp_matches(part, '^-?[0-9]')
          THEN CAST(CAST(split_part(part, ',', 1) AS DOUBLE) + 360 AS VARCHAR)
            || substr(part, strpos(part, ','))
          ELSE part END), '[') AS geom
      FROM read_parquet('{countries}')
  earthquakes:
    query: |
      SELECT
        CASE WHEN longitude < {west} THEN longitude + 360 ELSE longitude END AS longitude,
        latitude, sqrt(greatest(depth, 0)) AS shade, pow(10, (mag - 4.5) / 2) AS size
      FROM read_parquet('{quakes}')
      ORDER BY depth
plot:
  - mark: frame
    fill: "#4a7fb512"
    stroke: none
  - mark: geo
    data: {{ from: countries }}
    fill: "#7f7a7540"
    stroke: "var(--plot-background)"
    strokeWidth: 0.5
  - mark: dot
    data: {{ from: earthquakes }}
    x: longitude
    y: latitude
    r: size
    fill: shade
    fillOpacity: 0.8
colorScheme: viridis
xDomain: [{west}, {east}]
yDomain: [{south}, {north}]
rRange: [{smallest}, {largest}]
width: {width}
height: {height}
"##
    )
}

/// `path` as the inside of a SQL string literal.
fn quoted(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::{compose, covering, degrees_shown, DoorMap, Pending, Want, BLEED, MIN_SIDE};
    use crate::design::Mode;

    /// A degree is the same size across and down at any shape of box, and no
    /// box shows more than the world once round.
    #[test]
    fn a_degree_is_the_same_size_across_and_down() {
        for (width, height) in [(824, 560), (548, 387), (1600, 300), (300, 900)] {
            let ((west, east), (south, north)) = degrees_shown(width, height);
            let across = f64::from(width) / (east - west);
            let down = f64::from(height) / (north - south);
            assert!(
                (across - down).abs() < 1e-9,
                "{width}x{height}: {across} points a degree across, {down} down"
            );
            assert!(east - west <= 360.0 + 1e-9, "{width}x{height}");
        }
    }

    /// The map composes from the files this build carries, for the box it was
    /// asked for, in both themes. What it draws is held by the front door's
    /// pictures (`front_door_light_surface`, `front_door_dark_surface`).
    #[test]
    fn the_map_composes_from_the_bundled_earthquakes() {
        for mode in [Mode::Light, Mode::Dark] {
            let composed = compose(824, 560, mode).expect("the map composes");
            assert_eq!(
                (composed.width, composed.height),
                (824 + 2 * BLEED, 560 + 2 * BLEED)
            );
            assert_eq!(composed.mode, mode);
            assert!(
                !composed.scene.encoding().is_empty(),
                "{mode:?}: an empty map"
            );
        }
    }

    /// A composition the door is left during is let go rather than waited on.
    #[test]
    fn leaving_the_door_lets_go_of_a_map_under_way() {
        let want = Want {
            width: MIN_SIDE,
            height: MIN_SIDE,
            mode: Mode::Light,
        };
        let (_send, answer) = std::sync::mpsc::channel();
        let mut map = DoorMap {
            pending: Some(Pending { want, answer }),
            ..DoorMap::default()
        };
        assert!(map.is_pending());
        map.hide();
        assert!(!map.is_pending());
    }

    /// A box of another shape takes the middle of the picture, unstretched.
    #[test]
    fn a_picture_of_another_shape_is_cropped_and_not_stretched() {
        let part = covering(egui::vec2(800.0, 400.0), egui::vec2(400.0, 400.0));
        assert!((part.width() - 0.5).abs() < 1e-6 && (part.height() - 1.0).abs() < 1e-6);
        assert!((part.center().x - 0.5).abs() < 1e-6);
    }
}
