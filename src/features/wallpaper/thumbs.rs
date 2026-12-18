//! Previews for the wallpaper grid: freedesktop large and x-large thumbnails
//! made and saved here when missing or stale. GTK crops each one to the
//! cell. Two worker threads take the requests; one for a cell that has
//! scrolled away by then is skipped.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use gtk::{gdk, gdk_pixbuf::Pixbuf, gio, glib};

/// The "large" size of the thumbnail spec.
const SIZE: i32 = 256;
const WORKERS: usize = 2;
/// Larger images are refused: gdk-pixbuf may decode them at full size first.
const MAX_PIXELS: i64 = 8192 * 8192;

/// Pixels decoded on a worker; a `Pixbuf` may not cross threads.
pub struct Decoded {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
}

impl Decoded {
    // Downsample the swatch on the worker. Uploading a 512px poster for
    // a 150px tile can make GL build mipmaps during the first transition.
    #[allow(dead_code)]
    pub(super) fn swatch(&self) -> Option<Self> {
        if self.width.max(self.height) <= SIZE { return None; }
        let source = Pixbuf::from_bytes(&self.bytes, gtk::gdk_pixbuf::Colorspace::Rgb,
            self.alpha, 8, self.width, self.height, self.stride as i32);
        let image = source.scale_simple((self.width/2).max(1), (self.height/2).max(1),
            gtk::gdk_pixbuf::InterpType::Bilinear)?;
        Some(Self::from_pixbuf(&image))
    }

    /// Sample the rendered region after a centred cover crop, on the worker.
    pub fn bright_region(&self, screen: (i32, i32), area: (i32, i32, i32, i32)) -> bool {
        let (sw, sh) = screen;
        let (x, y, w, h) = area;
        let scale = (sw as f64 / self.width as f64).max(sh as f64 / self.height as f64);
        let at = |start: i32, length: i32, output: i32, image: i32, i: i32| {
            let local = start + i * length / 24 - output / 2;
            (f64::from(local) / scale + f64::from(image) / 2.).clamp(0., f64::from(image - 1)) as usize
        };
        let mut bright = 0;
        for line in 0..24 {
            let offset = at(y, h, sh, self.height, line) * self.stride;
            for col in 0..24 {
                let i = offset + at(x, w, sw, self.width, col) * if self.alpha { 4 } else { 3 };
                let rgb = &self.bytes[i..i + 3];
                let luma = 54 * u32::from(rgb[0]) + 183 * u32::from(rgb[1]) + 19 * u32::from(rgb[2]);
                if luma > 108 * 256 { bright += 1; }
            }
        }
        bright > 24 * 24 / 8
    }

    pub fn texture(self) -> gdk::Texture {
        let format = if self.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
        gdk::MemoryTexture::new(self.width, self.height, format, &self.bytes, self.stride).into()
    }

    fn from_pixbuf(pixbuf: &Pixbuf) -> Self {
        Self {
            bytes: pixbuf.read_pixel_bytes(),
            width: pixbuf.width(),
            height: pixbuf.height(),
            stride: pixbuf.rowstride() as usize,
            alpha: pixbuf.has_alpha(),
        }
    }
}

/// Fit without cropping. Only one enlarged preview is decoded at a time.
pub fn enlarged(path: &Path) -> Option<Decoded> {
    scaled(path, 1100, 560)
}

/// Keep one monitor-sized copy for large originals. Thumbnails alone look soft
/// while a multi-megapixel PNG or JPEG is decoded again during a quick reversal.
pub(in crate::features) fn backdrop(path: &Path, width: i32) -> Option<Decoded> {
    let uri = glib::filename_to_uri(path, None).ok()?;
    let key = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri)?;
    let cache = glib::user_cache_dir().join("yamato/style-previews").join(format!("{key}-{width}-rgb.jpg"));
    let near = path.file_name().and_then(|s| s.to_str()).and_then(|s| s.strip_suffix(".far.png"))
        .map(|part| path.with_file_name(format!("{part}.near.png")));
    if let Ok(stamp) = cache.metadata().and_then(|m| m.modified())
        && path.metadata().and_then(|m| m.modified()).is_ok_and(|t| t <= stamp)
        && near.as_ref().is_none_or(|p| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t <= stamp))
        && let Ok(pixbuf) = Pixbuf::from_file(&cache)
    {
        return Some(Decoded::from_pixbuf(&pixbuf));
    }
    let (_, w, h) = Pixbuf::file_info(path)?;
    if i64::from(w) * i64::from(h) > MAX_PIXELS || w < 1 || h < 1 { return None; }
    let pixbuf = Pixbuf::from_file_at_scale(path, width.min(w), width.min(h), true).ok()?;
    if let Some(near) = &near
        && let Ok(layer) = Pixbuf::from_file_at_scale(near, pixbuf.width(), pixbuf.height(), false)
    {
        layer.composite(&pixbuf, 0, 0, pixbuf.width(), pixbuf.height(), 0., 0., 1., 1.,
            gtk::gdk_pixbuf::InterpType::Nearest, 255);
    }
    if (w > width || near.is_some() || path.metadata().is_ok_and(|m| m.len() >= 2_000_000))
        && let Some(rgb) = for_jpeg(&pixbuf)
    {
        cache_image(&rgb, &cache, "jpeg", &[("quality", "96")]);
        return Some(Decoded::from_pixbuf(&rgb));
    }
    Some(Decoded::from_pixbuf(&pixbuf))
}

// Some GdkPixbuf JPEG encoders save a four-channel source as grayscale.
// Composite transparent pixels on black, just like the wallpaper host.
fn for_jpeg(image: &Pixbuf) -> Option<Pixbuf> {
    if !image.has_alpha() {
        return Some(image.clone());
    }
    let (w, h) = (image.width(), image.height());
    let rgb = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, w, h)?;
    rgb.fill(0x000000ff);
    image.composite(&rgb, 0, 0, w, h, 0., 0., 1., 1., gtk::gdk_pixbuf::InterpType::Nearest, 255);
    Some(rgb)
}

fn scaled(path: &Path, width: i32, height: i32) -> Option<Decoded> {
    let (_, w, h) = Pixbuf::file_info(path)?;
    if i64::from(w) * i64::from(h) > MAX_PIXELS {
        return None;
    }
    let image = Pixbuf::from_file_at_scale(path, width.min(w), height.min(h), true).ok()?;
    Some(Decoded::from_pixbuf(&image))
}

pub enum Outcome {
    Done(Decoded),
    Failed,
    Skipped,
}

struct LoaderInner {
    queue: RefCell<VecDeque<(String, bool)>>,
    active: Cell<usize>,
    done: async_channel::Sender<(String, Outcome)>,
    /// Paths shown by a cell right now.
    wanted: Arc<Mutex<HashSet<String>>>,
    /// Requested and not answered yet.
    pending: RefCell<HashSet<String>>,
}

pub struct Loader(Rc<LoaderInner>);

impl Loader {
    pub fn new() -> (Self, async_channel::Receiver<(String, Outcome)>) {
        let (done, results) = async_channel::unbounded();
        let inner = Rc::new(LoaderInner {
            queue: RefCell::default(),
            active: Cell::new(0),
            done,
            wanted: Arc::default(),
            pending: RefCell::default(),
        });
        (Self(inner), results)
    }

    /// Marks `path` as on screen and queues it; false if it was queued already.
    pub fn want(&self, path: &str, wide: bool) -> bool {
        if let Ok(mut w) = self.0.wanted.lock() {
            w.insert(path.to_owned());
        }
        if !self.0.pending.borrow_mut().insert(path.to_owned()) {
            return false;
        }
        self.0.queue.borrow_mut().push_back((path.to_owned(), wide));
        pump(&self.0);
        true
    }

    pub fn unwant(&self, path: &str) {
        if let Ok(mut w) = self.0.wanted.lock() {
            w.remove(path);
        }
    }

    /// A result for `path` arrived.
    pub fn answered(&self, path: &str) -> bool {
        self.0.pending.borrow_mut().remove(path);
        self.0.wanted.lock().is_ok_and(|w| w.contains(path))
    }
}

fn pump(inner: &Rc<LoaderInner>) {
    while inner.active.get() < WORKERS {
        let Some((path, wide)) = inner.queue.borrow_mut().pop_front() else { break };
        inner.active.set(inner.active.get() + 1);
        let weak = Rc::downgrade(inner);
        let wanted = inner.wanted.clone();
        let done = inner.done.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let still = wanted.lock().map(|w| w.contains(&path)).unwrap_or(false);
                let outcome = if !still {
                    Outcome::Skipped
                } else if wide && path.ends_with(".far.png") {
                    backdrop(Path::new(&path), 512).map_or(Outcome::Failed, Outcome::Done)
                } else {
                    preview(Path::new(&path), wide).map_or(Outcome::Failed, Outcome::Done)
                };
                (path, outcome)
            })
            .await;
            if let Ok(item) = result {
                let _ = done.try_send(item);
            }
            if let Some(inner) = weak.upgrade() {
                inner.active.set(inner.active.get().saturating_sub(1));
                pump(&inner);
            }
        });
    }
}

fn mtime(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs())
}

fn thumbnail_path(uri: &str, wide: bool) -> PathBuf {
    let md5 = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri).unwrap_or_default();
    let dir = if wide { "thumbnails/x-large" } else { "thumbnails/large" };
    glib::user_cache_dir().join(dir).join(format!("{md5}.png"))
}

pub(in crate::features) fn preview(path: &Path, wide: bool) -> Option<Decoded> {
    let uri = glib::filename_to_uri(path, None).ok()?;
    let mtime = mtime(path)?;
    let cached = thumbnail_path(&uri, wide);
    let fresh = Pixbuf::from_file(&cached)
        .ok()
        .filter(|p| p.option("tEXt::Thumb::MTime").is_none_or(|m| m.as_str() == mtime.to_string()));
    let pixbuf = match fresh {
        Some(p) => p,
        None => make(path, &uri, mtime, &cached, if wide { 512 } else { SIZE })?,
    };
    Some(Decoded::from_pixbuf(&pixbuf))
}

/// Fits the image into the requested square and saves it with its URI and
/// mtime, through a temporary file.
fn make(path: &Path, uri: &str, mtime: u64, cached: &Path, size: i32) -> Option<Pixbuf> {
    let (_, width, height) = Pixbuf::file_info(path)?;
    if i64::from(width) * i64::from(height) > MAX_PIXELS {
        return None;
    }
    let pixbuf = Pixbuf::from_file_at_scale(path, size.min(width), size.min(height), true).ok()?;
    let mtime = mtime.to_string();
    cache_image(&pixbuf, cached, "png", &[("tEXt::Thumb::URI", uri), ("tEXt::Thumb::MTime", mtime.as_str())]);
    Some(pixbuf)
}

fn cache_image(pixbuf: &Pixbuf, cached: &Path, format: &str, options: &[(&str, &str)]) {
    let Some(dir) = cached.parent() else { return };
    if std::fs::create_dir_all(dir).is_ok() {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = cached.with_extension(format!("yamato-{}-{seq}.tmp", std::process::id()));
        match pixbuf.savev(&tmp, format, options) {
            Ok(()) => {
                let _ = std::fs::rename(&tmp, cached);
            }
            Err(e) => {
                log::debug!("wallpaper: thumbnail {}: {e}", cached.display());
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_rgba_wallpapers_keep_their_colour_in_the_jpeg_cache() {
        let image = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 8, 8).unwrap();
        image.fill(0x74f7eaff);
        let rgb = for_jpeg(&image).unwrap();
        assert_eq!(rgb.n_channels(), 3);
        assert_eq!(&rgb.read_pixel_bytes()[..3], &[0x74, 0xf7, 0xea]);
    }

    #[test]
    fn contrast_uses_the_visible_crop_at_the_clock_not_the_whole_picture() {
        let mut data = vec![255; 100 * 100 * 4];
        for row in 25..75 {
            data[row * 400..row * 400 + 200].fill(0);
        }
        let image = Decoded { bytes: glib::Bytes::from_owned(data), width: 100, height: 100, stride: 400, alpha: true };
        assert!(!image.bright_region((200, 100), (0, 0, 98, 100)));
        assert!(image.bright_region((200, 100), (110, 5, 90, 90)));
        assert!(image.bright_region((100, 100), (0, 0, 40, 20)));
    }

    #[test]
    fn thumbnail_name_is_md5_of_uri() {
        // `echo -n file:///tmp/a.png | md5sum`
        let path = thumbnail_path("file:///tmp/a.png", false);
        let wide = thumbnail_path("file:///tmp/a.png", true);
        assert_ne!(path, wide);
        assert_eq!(path.file_name(), wide.file_name());
        assert!(wide.parent().unwrap().ends_with("thumbnails/x-large"));
        assert_eq!(path.file_name().unwrap(), "a04bfd79b77efaccf5f6adb271b86f1e.png");
    }
}
