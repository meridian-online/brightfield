//! The pictures an `image` mark draws: read off the window's thread, from the
//! web, from the chart's own folder, or out of a `data:` address.
//!
//! A chart's file is often somebody else's, and so are the addresses in its
//! data, so each read is bounded: how many pictures, how large, for how long,
//! and from where. A picture outside a bound is left out and counted, and the
//! rest of the chart is drawn. Nothing is asked of the web for a chart in a
//! Protocol nobody has trusted.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use arrow::record_batch::RecordBatch;
use brightfield_engine::error::EngineError;
use brightfield_render::channel::ChannelMap;
use brightfield_render::mark::{picture_sources, Picture, Pictures};
use brightfield_spec::ast::Spec;
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::ParseWarning;

/// The pictures one chart may ask for.
const MOST_PICTURES: usize = 2_000;
/// The bytes one picture may take, and a chart's pictures together.
const PICTURE_BYTES: u64 = 10 * 1024 * 1024;
const CHART_BYTES: u64 = 200 * 1024 * 1024;
/// The pixels one picture may hold, and a chart's pictures together.
const PICTURE_PIXELS: u64 = 40_000_000;
const CHART_PIXELS: u64 = 200_000_000;
/// How long to wait for a server to answer at all, for its next bytes, for a
/// whole picture, and for everything asked for at once.
const CONNECT: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(10);
const PICTURE_TIME: Duration = Duration::from_secs(30);
const REQUEST_TIME: Duration = Duration::from_secs(60);
/// The pictures read at once.
const AT_ONCE: usize = 6;
/// The least time between two redraws of a page whose pictures are landing.
pub(crate) const REDRAW: Duration = Duration::from_millis(400);
/// The longest side an SVG is drawn at, and the least its longest side is drawn
/// at, so a small one stays sharp when a mark draws it larger.
const SVG_MOST: f32 = 2_048.0;
const SVG_LEAST: f32 = 512.0;

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The pictures of one chart: a handle, whose clones share what was read. The
/// reads under way stop when the last handle is dropped.
#[derive(Clone)]
pub struct PictureStore(Arc<Shared>);

struct Shared {
    from: Reach,
    confined: bool,
    read_only: bool,
    state: Mutex<State>,
    landed: Condvar,
}

/// Where a chart's pictures may be read from.
#[derive(Debug, Clone)]
struct Reach {
    /// The chart's folder. A path is read only from inside it.
    folder: Option<PathBuf>,
    /// Whether the web may be asked.
    web: bool,
}

#[derive(Default)]
struct State {
    read: Arc<Pictures>,
    asked: HashSet<String>,
    waiting: VecDeque<String>,
    /// Each picture not yet read, and when it is given up on.
    pending: HashMap<String, Instant>,
    readers: usize,
    bytes: u64,
    pixels: u64,
    /// What each picture took of those two.
    took: HashMap<String, (u64, u64)>,
    /// The pictures left out because the others had filled the chart's limits,
    /// each with what `cleared` stood at when it was.
    no_room: HashMap<String, u64>,
    /// Raised each time pictures no longer drawn are let go of.
    cleared: u64,
    /// Raised by each picture that lands, read or not.
    revision: u64,
    wake: Option<Wake>,
}

impl PictureStore {
    /// The store of a chart in `folder`. `confined` is a chart drawn from what
    /// it carries alone, which asks nothing of the web.
    #[must_use]
    pub fn new(folder: Option<&Path>, confined: bool) -> Self {
        // The folder of a chart named without one, which the system reads as `.`.
        let folder = folder.map(|f| {
            if f.as_os_str().is_empty() {
                Path::new(".")
            } else {
                f
            }
        });
        Self(Arc::new(Shared {
            from: Reach {
                folder: folder.map(Path::to_path_buf),
                web: !confined && !folder.is_some_and(in_an_untrusted_protocol),
            },
            confined,
            read_only: false,
            state: Mutex::default(),
            landed: Condvar::new(),
        }))
    }

    /// Moves each time another picture lands (read or refused).
    #[must_use]
    pub(crate) fn revision(&self) -> u64 {
        self.0.state().revision
    }

    /// A read-only store holding the pictures already landed here, plus the
    /// revision they came from. Composing a thumbnail with this store draws
    /// every landed picture without starting new reads or dropping pictures
    /// from the live chart.
    #[must_use]
    pub(crate) fn read_only_snapshot(&self) -> (Self, u64) {
        let state = self.0.state();
        let revision = state.revision;
        let snap = State {
            read: Arc::clone(&state.read),
            pending: state.pending.clone(),
            ..State::default()
        };
        (
            Self(Arc::new(Shared {
                from: self.0.from.clone(),
                confined: self.0.confined,
                read_only: true,
                state: Mutex::new(snap),
                landed: Condvar::new(),
            })),
            revision,
        )
    }

    /// Whether the chart is drawn from what it carries alone.
    #[must_use]
    pub fn is_confined(&self) -> bool {
        self.0.confined
    }

    /// Have each picture that lands call `wake` from its thread.
    pub fn set_wake(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.0.state().wake = Some(Arc::new(wake));
    }

    /// Whether a wake is set.
    #[must_use]
    pub fn has_wake(&self) -> bool {
        self.0.state().wake.is_some()
    }

    /// Let go of the pictures a chart that now draws `wanted` no longer shows,
    /// when what it has read is near a limit, so the limits hold what is drawn
    /// now and not what was drawn before. A picture left out for want of room is
    /// asked for again once this has made some.
    pub(crate) fn let_go_of_others(&self, wanted: &[String]) {
        if self.0.read_only {
            return;
        }
        let mut state = self.0.state();
        let more = wanted.iter().filter(|s| !state.asked.contains(*s)).count();
        let near = state.asked.len() + more > MOST_PICTURES
            || state.bytes > CHART_BYTES / 2
            || state.pixels > CHART_PIXELS / 2;
        let short = wanted.iter().any(|s| state.no_room.contains_key(s));
        if !(short || (near && more > 0)) {
            return;
        }
        let keep: HashSet<&String> = wanted.iter().collect();
        let others: Vec<String> = state
            .asked
            .iter()
            .filter(|s| !keep.contains(s) && !state.pending.contains_key(*s))
            .cloned()
            .collect();
        if !others.is_empty() {
            state.cleared += 1;
        }
        for src in others {
            state.forget(&src);
        }
        // One whose reader has yet to land it waits for that, or the reader
        // would land its refusal over the second try.
        let retry: Vec<String> = state
            .no_room
            .iter()
            .filter(|(src, at)| **at < state.cleared && !state.pending.contains_key(*src))
            .map(|(src, _)| src.clone())
            .collect();
        for src in retry {
            state.forget(&src);
        }
    }

    /// Start reading each of `sources` not asked for before.
    pub(crate) fn request(&self, sources: &[String]) {
        if sources.is_empty() || self.0.read_only {
            return;
        }
        let mut state = self.0.state();
        let until = Instant::now() + REQUEST_TIME;
        for src in sources {
            if state.asked.contains(src) {
                continue;
            }
            if state.asked.len() >= MOST_PICTURES {
                break;
            }
            state.asked.insert(src.clone());
            state.pending.insert(src.clone(), until);
            state.waiting.push_back(src.clone());
        }
        while state.readers < AT_ONCE.min(state.waiting.len()) {
            let store = Arc::downgrade(&self.0);
            let started = std::thread::Builder::new()
                .name("pictures".to_string())
                .spawn(move || read_waiting(&store));
            if started.is_err() {
                break;
            }
            state.readers += 1;
        }
        if state.readers == 0 {
            // No thread to read on: each is left out rather than waited for.
            state.waiting.clear();
            state.give_up(None);
        }
    }

    /// Wait until nothing asked for is still being read.
    pub fn wait(&self) {
        let mut state = self.0.state();
        loop {
            state.give_up(Some(Instant::now()));
            let Some(next) = state.pending.values().min().copied() else {
                return;
            };
            let left = next.saturating_duration_since(Instant::now());
            state = self
                .0
                .landed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// How long until a picture still being read is given up on, or `None` when
    /// there is no such picture.
    #[must_use]
    pub fn pending_for(&self) -> Option<Duration> {
        let state = self.0.state();
        let next = state.pending.values().min()?;
        Some(next.saturating_duration_since(Instant::now()))
    }

    /// What has been read so far, and a number that moves when more has.
    pub(crate) fn snapshot(&self) -> (Arc<Pictures>, u64) {
        let state = self.0.state();
        (Arc::clone(&state.read), state.revision)
    }

    /// Whether a page drawn `since` with the pictures of `revision` should be
    /// drawn again: one has landed, and either it was the last or the page has
    /// stood long enough.
    pub(crate) fn owes_a_redraw(&self, revision: u64, since: Instant) -> bool {
        let mut state = self.0.state();
        state.give_up(Some(Instant::now()));
        state.revision != revision && (state.pending.is_empty() || since.elapsed() >= REDRAW)
    }

    /// The note a page of `wanted` owes: how many of its pictures were left
    /// out. A picture still being read is not counted. It speaks of trust only
    /// when one of them is on the web, since trust would not bring back another.
    pub(crate) fn left_out(&self, wanted: &[String]) -> Option<ParseWarning> {
        let state = self.0.state();
        let missing: Vec<&String> = wanted
            .iter()
            .filter(|src| {
                !state.pending.contains_key(*src) && state.read.get(src.as_str()).is_none()
            })
            .collect();
        let web = |src: &&String| matches!(scheme(src).as_deref(), Some("http" | "https"));
        (!missing.is_empty()).then(|| ParseWarning::PicturesLeftOut {
            missing: missing.len(),
            total: wanted.len(),
            untrusted: !self.0.from.web && missing.iter().any(web),
        })
    }
}

impl std::fmt::Debug for PictureStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PictureStore")
            .field("from", &self.0.from)
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Drop `src` as though it had not been asked for.
    fn forget(&mut self, src: &str) {
        self.asked.remove(src);
        self.no_room.remove(src);
        Arc::make_mut(&mut self.read).remove(src);
        if let Some((bytes, pixels)) = self.took.remove(src) {
            self.bytes -= bytes;
            self.pixels -= pixels;
        }
    }

    /// Note that `src` is left out for want of room.
    fn refuse(&mut self, src: &str) {
        self.no_room.insert(src.to_string(), self.cleared);
    }

    /// Record what reading `src` came to, unless it was given up on.
    fn land(&mut self, src: &str, picture: Option<Picture>) {
        if self.pending.remove(src).is_some() {
            Arc::make_mut(&mut self.read).insert(src, picture);
            self.revision += 1;
        }
    }

    /// Give up on each picture due by `now`, or with `None` on
    /// those still being read.
    fn give_up(&mut self, now: Option<Instant>) {
        let late: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, due)| now.is_none_or(|now| **due <= now))
            .map(|(src, _)| src.clone())
            .collect();
        for src in late {
            self.land(&src, None);
        }
    }
}

/// Read pictures until none is waiting or the store is gone.
fn read_waiting(store: &Weak<Shared>) {
    let agent = ureq::AgentBuilder::new()
        .user_agent(&crate::user_agent::brightfield_user_agent())
        .timeout_connect(CONNECT)
        .timeout_read(SILENCE)
        .build();
    loop {
        let Some(shared) = store.upgrade() else {
            return;
        };
        let (src, from) = {
            let mut state = shared.state();
            state.give_up(Some(Instant::now()));
            let next = loop {
                match state.waiting.pop_front() {
                    Some(src) if state.pending.contains_key(&src) => break Some(src),
                    Some(_) => {}
                    None => break None,
                }
            };
            let Some(src) = next else {
                state.readers -= 1;
                return;
            };
            (src, shared.from.clone())
        };
        drop(shared);
        // A decoder that panics on a damaged file loses that picture alone.
        let picture = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let bytes = read(&src, &from, &agent, store)?;
            decode(&bytes, |pixels| spend_pixels(store, &src, pixels))
        }))
        .ok()
        .flatten();
        let Some(shared) = store.upgrade() else {
            return;
        };
        let wake = {
            let mut state = shared.state();
            state.land(&src, picture);
            state.wake.clone()
        };
        shared.landed.notify_all();
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// Take `more` from the bytes a chart's pictures may hold together. False when
/// there is no room, or no chart left to read for.
fn spend_bytes(store: &Weak<Shared>, src: &str, more: u64) -> bool {
    store.upgrade().is_some_and(|shared| {
        let mut state = shared.state();
        state.bytes += more;
        state.took.entry(src.to_string()).or_default().0 += more;
        let room = state.bytes <= CHART_BYTES;
        if !room {
            state.refuse(src);
        }
        room
    })
}

/// Take `more` from the pixels a chart's pictures may hold together, when there
/// is room for them.
fn spend_pixels(store: &Weak<Shared>, src: &str, more: u64) -> bool {
    store.upgrade().is_some_and(|shared| {
        let mut state = shared.state();
        if more > PICTURE_PIXELS {
            return false;
        }
        let room = state.pixels + more <= CHART_PIXELS;
        if room {
            state.pixels += more;
            state.took.entry(src.to_string()).or_default().1 += more;
        } else {
            state.refuse(src);
        }
        room
    })
}

/// What stands before the colon of `src`, in lower case; `None` for a path.
fn scheme(src: &str) -> Option<String> {
    src.split_once(':').map(|(s, _)| s.to_ascii_lowercase())
}

/// The bytes `src` names, or `None` when it may not be read, cannot be, or is
/// larger than a picture may be.
fn read(src: &str, from: &Reach, agent: &ureq::Agent, store: &Weak<Shared>) -> Option<Vec<u8>> {
    match scheme(src).as_deref() {
        Some("data") => {
            if src.len() as u64 > PICTURE_BYTES * 2 {
                return None;
            }
            let (bytes, _) = data_url::DataUrl::process(src).ok()?.decode_to_vec().ok()?;
            let size = bytes.len() as u64;
            (size <= PICTURE_BYTES && spend_bytes(store, src, size)).then_some(bytes)
        }
        Some("http" | "https") if from.web => {
            let response = agent.get(src).call().ok()?;
            read_bounded(response.into_reader(), store, src)
        }
        Some("http" | "https" | "blob" | "file") => None,
        _ => {
            let folder = from.folder.as_deref()?.canonicalize().ok()?;
            let file = folder
                .join(src.trim_start_matches('/'))
                .canonicalize()
                .ok()?;
            if !file.starts_with(&folder) || !file.is_file() {
                return None;
            }
            read_bounded(std::fs::File::open(file).ok()?, store, src)
        }
    }
}

/// The bytes of `reader`, or `None` when it is longer than a picture may be, takes
/// too long, or fills what the chart may hold.
fn read_bounded(mut reader: impl Read, store: &Weak<Shared>, src: &str) -> Option<Vec<u8>> {
    let started = Instant::now();
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let n = match reader.read(&mut chunk) {
            Ok(0) => return Some(bytes),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() as u64 > PICTURE_BYTES
            || started.elapsed() > PICTURE_TIME
            || !spend_bytes(store, src, n as u64)
        {
            return None;
        }
    }
}

/// The picture in `bytes`: a PNG, a JPEG, a GIF's first frame, a WebP or an
/// SVG. `room` is asked, before anything is decoded, whether that many pixels
/// may be held.
fn decode(bytes: &[u8], room: impl Fn(u64) -> bool) -> Option<Picture> {
    use image::{ImageDecoder, ImageFormat};
    let guessed = image::guess_format(bytes).ok();
    let Some(format) = guessed else {
        return decode_svg(bytes, room);
    };
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return None;
    }
    let mut decoder = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    if !room(u64::from(width) * u64::from(height)) {
        return None;
    }
    // A photograph taken on its side says so beside its pixels, and a browser
    // turns it upright.
    let upright = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(upright);
    let rgba = picture.into_rgba8();
    Picture::new(rgba.width(), rgba.height(), rgba.into_raw())
}

/// The SVG in `bytes`, drawn once at a size a mark is likely to need. A picture
/// it links to is left out, whether a file or an address. One it holds is drawn
/// when its header says there is room for it.
fn decode_svg(bytes: &[u8], room: impl Fn(u64) -> bool) -> Option<Picture> {
    use resvg::{tiny_skia, usvg};
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<svg") {
        return None;
    }
    // The renderer decodes a picture held inside whole, whatever size it is
    // drawn at.
    let held = AtomicU64::new(0);
    let read_held = usvg::ImageHrefResolver::default_data_resolver();
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    options.image_href_resolver.resolve_data = Box::new(|mime, data, options: &usvg::Options| {
        let kind = read_held(mime, data, options)?;
        let (bytes, format) = match &kind {
            usvg::ImageKind::PNG(b) => (b, image::ImageFormat::Png),
            usvg::ImageKind::JPEG(b) => (b, image::ImageFormat::Jpeg),
            usvg::ImageKind::GIF(b) => (b, image::ImageFormat::Gif),
            usvg::ImageKind::WEBP(b) => (b, image::ImageFormat::WebP),
            // Its own pictures came through here as it was read.
            usvg::ImageKind::SVG(_) => return Some(kind),
        };
        let (width, height) =
            image::ImageReader::with_format(Cursor::new(bytes.as_slice()), format)
                .into_dimensions()
                .ok()?;
        let pixels = u64::from(width) * u64::from(height);
        let before = held.fetch_add(pixels, Ordering::Relaxed);
        (before.saturating_add(pixels) <= PICTURE_PIXELS).then_some(kind)
    });
    if text.contains("<text") {
        static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
        options.fontdb = Arc::clone(FONTS.get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            Arc::new(fonts)
        }));
    }
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    let scale = longest.clamp(SVG_LEAST, SVG_MOST) / longest;
    let side = |v: f32| (v * scale).round().max(1.0) as u32;
    let (width, height) = (side(size.width()), side(size.height()));
    let held = held.load(Ordering::Relaxed).min(PICTURE_PIXELS);
    if !room(u64::from(width) * u64::from(height) + held) {
        return None;
    }
    let mut drawn = tiny_skia::Pixmap::new(width, height)?;
    let fitted = tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, fitted, &mut drawn.as_mut());
    let rgba = drawn
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let c = pixel.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Picture::new(width, height, rgba)
}

/// Whether `folder` is a Protocol's, or sits at any depth in one, that nobody
/// has trusted. A folder the system cannot place is held to be.
fn in_an_untrusted_protocol(folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return true;
    };
    folder
        .ancestors()
        .find(|dir| dir.join(crate::open_queue::MANIFEST).is_file())
        .is_some_and(|dir| !crate::trust::Store::current().is_trusted(dir))
}

/// Whether an `image` mark over `batch` names a picture `read` does not hold.
pub(crate) fn lacks_one(batch: &RecordBatch, channels: &ChannelMap, read: &Pictures) -> bool {
    picture_sources(batch, channels)
        .iter()
        .flatten()
        .any(|src| read.get(src).is_none())
}

/// The address of each picture the `image` marks of `spec` draw over `results`,
/// one result to a mark, each address once.
pub(crate) fn wanted(
    spec: &Spec,
    results: &[Result<Vec<RecordBatch>, EngineError>],
) -> Vec<String> {
    let marks = brightfield_sql::collect_marks(spec);
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    for (mark, result) in marks.into_iter().zip(results) {
        let (MarkKind::Image, Ok(batches)) = (mark.kind, result) else {
            continue;
        };
        let channels = ChannelMap::from_mark_in_spec(mark, None, &spec.params);
        for batch in batches {
            for src in picture_sources(batch, &channels).into_iter().flatten() {
                if seen.insert(src.clone()) {
                    wanted.push(src);
                }
            }
        }
    }
    wanted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("a PNG is written");
        bytes.into_inner()
    }

    /// A server on this machine that answers each request with `body`, and
    /// counts them.
    fn serve(body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("its address"));
        let count = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&count);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0; 4096]);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (address, count)
    }

    fn read_all(store: &PictureStore, sources: &[&str]) -> Vec<bool> {
        let sources: Vec<String> = sources.iter().map(|s| (*s).to_string()).collect();
        store.request(&sources);
        store.wait();
        let (read, _) = store.snapshot();
        sources.iter().map(|src| read.get(src).is_some()).collect()
    }

    #[test]
    fn a_picture_is_read_from_the_web_the_folder_and_its_own_address() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("a.png"), png(4, 2)).expect("written");
        let (web, count) = serve(png(3, 3));
        let store = PictureStore::new(Some(folder.path()), false);
        let held = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='20' \
                    height='10'><rect width='20' height='10' fill='red'/></svg>";
        assert_eq!(
            read_all(&store, &[&web, "a.png", "./a.png", held, "missing.png"]),
            [true, true, true, true, false]
        );
        assert_eq!(read_all(&store, &[&web]), [true]);
        assert_eq!(
            count.load(Ordering::SeqCst),
            1,
            "a picture is asked for once"
        );
    }

    #[test]
    fn a_path_out_of_the_folder_is_not_read() {
        let above = tempfile::tempdir().expect("a folder");
        let folder = above.path().join("charts");
        std::fs::create_dir(&folder).expect("made");
        let secret = above.path().join("secret.png");
        std::fs::write(&secret, png(2, 2)).expect("written");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, folder.join("link.png")).expect("linked");
        let store = PictureStore::new(Some(&folder), false);
        let whole = secret.display().to_string();
        let file = format!("file://{whole}");
        assert_eq!(
            read_all(&store, &["../secret.png", "link.png", &whole, &file]),
            [false; 4]
        );
        let note = store.left_out(&["../secret.png".to_string()]);
        assert!(matches!(
            note,
            Some(ParseWarning::PicturesLeftOut {
                missing: 1,
                total: 1,
                untrusted: false
            })
        ));
    }

    /// The Protocol's own picture is drawn, and the web is not asked at all.
    #[test]
    fn an_untrusted_protocol_asks_nothing_of_the_web() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("arcform.yaml"), "name: x\n").expect("written");
        std::fs::write(folder.path().join("a.png"), png(2, 2)).expect("written");
        let charts = folder.path().join("charts");
        let regional = charts.join("regional");
        std::fs::create_dir_all(&regional).expect("made");
        let (web, count) = serve(png(3, 3));
        let store = PictureStore::new(Some(folder.path()), false);
        assert_eq!(read_all(&store, &[&web, "a.png"]), [false, true]);
        // The note speaks of trust for the web's picture and not for a missing file.
        for (src, trust) in [(web.as_str(), true), ("missing.png", false)] {
            assert_eq!(read_all(&store, &[src]), [false]);
            assert!(
                matches!(
                    store.left_out(&[src.to_string()]),
                    Some(ParseWarning::PicturesLeftOut { missing: 1, untrusted, .. })
                        if untrusted == trust
                ),
                "{src}"
            );
        }
        let store = PictureStore::new(Some(&charts), false);
        assert_eq!(read_all(&store, &[&web]), [false]);
        let store = PictureStore::new(Some(&regional), false);
        assert_eq!(read_all(&store, &[&web]), [false]);
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    /// A chart opened as `chart.yaml` names no folder, which is the one it is
    /// opened from.
    #[test]
    fn an_empty_folder_is_the_one_the_app_was_started_in() {
        let store = PictureStore::new(Some(Path::new("")), false);
        assert_eq!(
            read_all(&store, &["tests/snapshots/specialist_marks_light.png"]),
            [true]
        );
    }

    /// A chart stepped through more pictures than it may hold at once draws each
    /// step's, and one step that asks for too many is still cut off.
    #[test]
    fn the_limits_hold_what_is_drawn_and_not_everything_ever_drawn() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("a.png"), png(2, 2)).expect("written");
        let step = |from: usize, n: usize| -> Vec<String> {
            (from..from + n)
                .map(|i| format!("{}a.png", "./".repeat(i)))
                .collect()
        };
        let store = PictureStore::new(Some(folder.path()), false);
        store.request(
            &(0..MOST_PICTURES)
                .map(|i| format!("{i}.png"))
                .collect::<Vec<_>>(),
        );
        store.wait();
        let next = step(1, 3);
        store.request(&next);
        store.wait();
        assert!(!store.snapshot().0.has(&next[0]), "the limit is reached");
        store.let_go_of_others(&next);
        store.request(&next);
        store.wait();
        let read = store.snapshot().0;
        assert!(next.iter().all(|src| read.get(src).is_some()));
        assert!(!read.has("0.png"), "the first step's are let go");
        {
            let state = store.0.state();
            assert_eq!(state.asked.len(), 3);
            assert_eq!(state.pixels, 12);
        }

        // One left out for want of room is read once there is some.
        store.0.state().pixels = CHART_PIXELS;
        let late = step(9, 1);
        store.request(&late);
        store.wait();
        assert!(store.snapshot().0.get(&late[0]).is_none());
        store.0.state().pixels = 12;
        store.let_go_of_others(&late);
        store.request(&late);
        store.wait();
        assert!(store.snapshot().0.get(&late[0]).is_some());
        // With nothing else to let go of, it is not asked for over and over.
        let revision = store.snapshot().1;
        store.0.state().refuse(&late[0]);
        store.let_go_of_others(&late);
        store.request(&late);
        store.wait();
        assert_eq!(store.snapshot().1, revision);
    }

    /// A picture refused for want of room whose reader has not landed it yet is
    /// left to land, and is asked for again after that, though the room was made
    /// before.
    #[test]
    fn a_refused_picture_still_being_read_is_asked_for_again_once_it_lands() {
        let store = PictureStore::new(None, false);
        let wanted = ["late.png".to_string()];
        {
            let mut state = store.0.state();
            state.asked.extend(["old.png".into(), "late.png".into()]);
            state
                .pending
                .insert("late.png".into(), Instant::now() + REQUEST_TIME);
            state.refuse("late.png");
        }
        store.let_go_of_others(&wanted);
        {
            let mut state = store.0.state();
            assert!(!state.asked.contains("old.png"), "room was made");
            assert!(state.asked.contains("late.png"), "its reader has it");
            state.land("late.png", None);
        }
        store.let_go_of_others(&wanted);
        assert!(!store.0.state().asked.contains("late.png"));
    }

    #[test]
    fn a_picture_past_a_limit_is_left_out() {
        let (large, _) = serve(vec![0; PICTURE_BYTES as usize + 1]);
        let store = PictureStore::new(None, false);
        assert_eq!(read_all(&store, &[&large]), [false]);
        // 41 million pixels in a few kilobytes.
        let refused = std::cell::Cell::new(0);
        let wide = png(8_200, 5_000);
        assert!(decode(&wide, |pixels| {
            refused.set(pixels);
            pixels <= PICTURE_PIXELS
        })
        .is_none());
        assert_eq!(refused.get(), 41_000_000);
        // One past the most a chart may ask for is never asked for.
        let many: Vec<String> = (0..=MOST_PICTURES).map(|i| format!("{i}.png")).collect();
        let store = PictureStore::new(None, false);
        store.request(&many);
        store.wait();
        let (read, revision) = store.snapshot();
        assert_eq!(revision, MOST_PICTURES as u64);
        assert!(!read.has(&many[MOST_PICTURES]));
        assert!(matches!(
            store.left_out(&many),
            Some(ParseWarning::PicturesLeftOut { missing, .. }) if missing == MOST_PICTURES + 1
        ));
    }

    /// An SVG's own links would otherwise read any file the reader can.
    #[test]
    fn an_svg_reads_no_other_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let linked = folder.path().join("linked.png");
        std::fs::write(&linked, png(10, 10)).expect("written");
        let svg = |href: &str| {
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' \
                 xmlns:xlink='http://www.w3.org/1999/xlink' width='10' height='10'>\
                 <image width='10' height='10' xlink:href='{href}'/></svg>"
            )
        };
        let solid = |svg: String| {
            let picture = decode(svg.as_bytes(), |pixels| pixels > 0).expect("an SVG");
            picture.pixels().iter().any(|byte| *byte != 0)
        };
        assert!(!solid(svg(&linked.display().to_string())));
        let held: String = png(10, 10).iter().map(|b| format!("%{b:02X}")).collect();
        assert!(solid(svg(&format!("data:image/png,{held}"))));
        // One of 41 million pixels is not decoded, straight or nested.
        let wide: String = png(8_200, 5_000)
            .iter()
            .map(|b| format!("%{b:02X}"))
            .collect();
        let wide = svg(&format!("data:image/png,{wide}"));
        let nested: String = wide.bytes().map(|b| format!("%{b:02X}")).collect();
        assert!(!solid(wide));
        assert!(!solid(svg(&format!("data:image/svg+xml,{nested}"))));
    }
}
