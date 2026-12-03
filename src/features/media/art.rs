//! Album art for the media panel. `file://` URLs are decoded in place, http(s) ones
//! are downloaded once into the cache; both happen on a worker thread.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use gtk::{gdk, gdk_pixbuf::Pixbuf, glib};

use crate::util;

const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Larger images are refused: gdk-pixbuf decodes them at full size before scaling.
const MAX_PIXELS: i64 = 4096 * 4096;
/// Cached downloads kept, newest first.
const KEEP: usize = 48;

static DOWNLOAD_WARNED: AtomicBool = AtomicBool::new(false);
static DECODE_WARNED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq)]
enum Source {
    File(PathBuf),
    Http(String),
}

fn source(url: &str) -> Option<Source> {
    if url.starts_with("file://") {
        return glib::filename_from_uri(url).ok().map(|(path, _)| Source::File(path));
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        return Some(Source::Http(url.to_owned()));
    }
    None
}

/// Decode size that keeps the shorter side at most `size` px (the art is shown
/// cropped to a square); -1 lets gdk-pixbuf derive the other side. Beyond 4:1 the
/// image fits a 4 × `size` box instead, so the long side stays bounded too.
fn scaled(width: i32, height: i32, size: i32) -> (i32, i32) {
    if width.max(height) > width.min(height).saturating_mul(4) {
        (4 * size, 4 * size)
    } else if width <= height {
        (width.min(size), -1)
    } else {
        (-1, height.min(size))
    }
}

/// Pixels decoded on the worker; a `Pixbuf` may not cross threads.
struct Decoded {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
}

impl Decoded {
    fn texture(self) -> gdk::Texture {
        let format = if self.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
        gdk::MemoryTexture::new(self.width, self.height, format, &self.bytes, self.stride).into()
    }
}

/// Loads `url` scaled for a `size` px square and calls `done` on the main thread
/// (immediately with `None` for unsupported URLs).
pub fn load(url: &str, size: i32, done: impl FnOnce(Option<gdk::Texture>) + 'static) {
    let Some(source) = source(url) else {
        log::debug!("album art: unsupported URL scheme");
        done(None);
        return;
    };
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(decode(source, size));
    });
    glib::spawn_future_local(async move {
        let decoded = rx.recv().await.ok().flatten();
        done(decoded.map(Decoded::texture));
    });
}

fn decode(source: Source, size: i32) -> Option<Decoded> {
    let (path, downloaded) = match source {
        Source::File(path) => (path, false),
        Source::Http(url) => (fetch(&url)?, true),
    };
    let Some((_, width, height)) = Pixbuf::file_info(&path) else {
        warn_once(&DECODE_WARNED, "album art: not an image");
        if downloaded {
            let _ = fs::remove_file(&path);
        }
        return None;
    };
    if i64::from(width) * i64::from(height) > MAX_PIXELS {
        warn_once(&DECODE_WARNED, "album art: image too large");
        return None;
    }
    let (w, h) = scaled(width, height, size);
    let pixbuf = match Pixbuf::from_file_at_scale(&path, w, h, true) {
        Ok(pixbuf) => pixbuf,
        Err(e) => {
            warn_once(&DECODE_WARNED, &format!("album art: {e}"));
            return None;
        }
    };
    DECODE_WARNED.store(false, Ordering::Relaxed);
    Some(Decoded {
        bytes: pixbuf.read_pixel_bytes(),
        width: pixbuf.width(),
        height: pixbuf.height(),
        stride: pixbuf.rowstride() as usize,
        alpha: pixbuf.has_alpha(),
    })
}

/// Returns the cached file for `url`, downloading it first if needed.
fn fetch(url: &str) -> Option<PathBuf> {
    let dir = util::cache_dir().join("art");
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, url)?;
    let path = dir.join(name.as_str());
    if path.is_file() {
        // Refresh the mtime so pruning keeps recently shown art.
        let _ = fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|f| f.set_modified(SystemTime::now()));
        return Some(path);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let bytes = agent
        .get(url)
        .call()
        .and_then(|mut response| response.body_mut().with_config().limit(MAX_BYTES).read_to_vec());
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            warn_once(&DOWNLOAD_WARNED, &format!("album art download failed: {e}"));
            return None;
        }
    };
    DOWNLOAD_WARNED.store(false, Ordering::Relaxed);
    if let Err(e) = util::write_atomic(&path, &bytes) {
        warn_once(&DOWNLOAD_WARNED, &format!("album art cache: {e}"));
        return None;
    }
    prune(&dir, KEEP);
    Some(path)
}

fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path) in files.drain(keep..) {
        let _ = fs::remove_file(path);
    }
}

fn warn_once(flag: &AtomicBool, message: &str) {
    if flag.swap(true, Ordering::Relaxed) {
        log::debug!("{message}");
    } else {
        log::warn!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources() {
        assert_eq!(
            source("file:///tmp/a%20b.png"),
            Some(Source::File(PathBuf::from("/tmp/a b.png")))
        );
        assert_eq!(source("https://x/y.jpg"), Some(Source::Http("https://x/y.jpg".into())));
        assert_eq!(source("data:image/png;base64,AAAA"), None);
        assert_eq!(source(""), None);
    }

    #[test]
    fn decode_size_covers_a_square() {
        assert_eq!(scaled(600, 600, 168), (168, -1));
        assert_eq!(scaled(1280, 720, 168), (-1, 168));
        assert_eq!(scaled(100, 400, 168), (100, -1));
        assert_eq!(scaled(168, 40_000, 168), (672, 672));
        assert_eq!(scaled(40_000, 168, 168), (672, 672));
        assert_eq!(scaled(168, 672, 168), (168, -1));
    }
}
