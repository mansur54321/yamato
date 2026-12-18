//! Album art for the media panel. `file://` URLs are decoded in place, http(s) ones
//! are downloaded once into the cache; both happen on a worker thread.

use std::cell::RefCell;
use std::collections::VecDeque;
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
/// Small in-memory cover cache for rapid track skipping / panel reopening.
const MEM_CACHE: usize = 4;

thread_local! {
    static RECENT: RefCell<VecDeque<(String, i32, gdk::Texture, gdk::Texture)>> = RefCell::default();
}

static DOWNLOAD_WARNED: AtomicBool = AtomicBool::new(false);
static DECODE_WARNED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq)]
enum Source {
    File(PathBuf),
    Http(String),
    Data(Vec<u8>),
}

fn source(url: &str) -> Option<Source> {
    if url.starts_with("file://") {
        return glib::filename_from_uri(url).ok().map(|(path, _)| Source::File(path));
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        return Some(Source::Http(url.to_owned()));
    }
    if let Some(rest) = url.strip_prefix("data:image/")
        && let Some((meta, b64)) = rest.split_once(',')
        && meta.ends_with(";base64")
        && b64.len() as u64 <= MAX_BYTES * 2
    {
        let bytes = glib::base64_decode(b64);
        if !bytes.is_empty() && bytes.len() as u64 <= MAX_BYTES {
            return Some(Source::Data(bytes));
        }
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
    fn from_pixbuf(pixbuf: &Pixbuf) -> Self {
        Self {
            bytes: pixbuf.read_pixel_bytes(),
            width: pixbuf.width(),
            height: pixbuf.height(),
            stride: pixbuf.rowstride() as usize,
            alpha: pixbuf.has_alpha(),
        }
    }

    fn texture(self) -> gdk::Texture {
        let format = if self.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
        gdk::MemoryTexture::new(self.width, self.height, format, &self.bytes, self.stride).into()
    }
}

/// Makes a tiny pre-blurred backdrop (24×24 + 2-pass box blur) off the main thread
/// so the media card never runs a live 24px GPU Gaussian blur at 30–200 FPS.
fn make_blurred(pixbuf: &Pixbuf) -> Option<Decoded> {
    let small = pixbuf.scale_simple(24, 24, gtk::gdk_pixbuf::InterpType::Bilinear)?;
    let (w, h, stride, alpha) = (
        small.width() as usize,
        small.height() as usize,
        small.rowstride() as usize,
        small.has_alpha(),
    );
    let bpp = if alpha { 4 } else { 3 };
    let mut buf = small.read_pixel_bytes().to_vec();
    let mut tmp = buf.clone();
    for _ in 0..2 {
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 4];
                let mut n = 0u32;
                for dy in -1i32..=1 {
                    let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    for dx in -1i32..=1 {
                        let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                        let off = ny * stride + nx * bpp;
                        for c in 0..bpp {
                            sum[c] += u32::from(buf[off + c]);
                        }
                        n += 1;
                    }
                }
                let out = y * stride + x * bpp;
                for c in 0..bpp {
                    tmp[out + c] = (sum[c] / n) as u8;
                }
            }
        }
        std::mem::swap(&mut buf, &mut tmp);
    }
    Some(Decoded {
        bytes: glib::Bytes::from_owned(buf),
        width: w as i32,
        height: h as i32,
        stride,
        alpha,
    })
}

/// Loads `url` scaled for a `size` px square on GLib's blocking pool and calls
/// `done` on the main thread with `(sharp, blurred_backdrop)`.
pub fn load(url: &str, size: i32, done: impl FnOnce(Option<(gdk::Texture, gdk::Texture)>) + 'static) {
    if let Some(hit) = RECENT.with(|cache| {
        let mut c = cache.borrow_mut();
        let pos = c.iter().position(|(u, s, _, _)| u == url && *s == size)?;
        let entry = c.remove(pos)?;
        let textures = (entry.2.clone(), entry.3.clone());
        c.push_front(entry);
        Some(textures)
    }) {
        done(Some(hit));
        return;
    }
    let Some(source) = source(url) else {
        log::debug!("album art: unsupported URL scheme");
        done(None);
        return;
    };
    let key = url.to_owned();
    glib::spawn_future_local(async move {
        let decoded = gtk::gio::spawn_blocking(move || decode(source, size)).await.ok().flatten();
        let textures = decoded.map(|(sharp, blur)| (sharp.texture(), blur.texture()));
        if let Some((ref sharp, ref blur)) = textures {
            RECENT.with(|cache| {
                let mut c = cache.borrow_mut();
                c.retain(|(u, s, _, _)| !(u == &key && *s == size));
                c.push_front((key, size, sharp.clone(), blur.clone()));
                while c.len() > MEM_CACHE {
                    c.pop_back();
                }
            });
        }
        done(textures);
    });
}

fn decode(source: Source, size: i32) -> Option<(Decoded, Decoded)> {
    let pixbuf = match source {
        Source::Data(raw) => {
            let stream = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(raw));
            Pixbuf::from_stream_at_scale(&stream, size, size, true, gtk::gio::Cancellable::NONE).ok()?
        }
        Source::File(path) => decode_file(&path, size, false)?,
        Source::Http(url) => decode_file(&fetch(&url)?, size, true)?,
    };
    let sharp = Decoded::from_pixbuf(&pixbuf);
    let blurred = make_blurred(&pixbuf).unwrap_or_else(|| Decoded::from_pixbuf(&pixbuf));
    Some((sharp, blurred))
}

fn decode_file(path: &Path, size: i32, downloaded: bool) -> Option<Pixbuf> {
    let Some((_, width, height)) = Pixbuf::file_info(path) else {
        warn_once(&DECODE_WARNED, "album art: not an image");
        if downloaded {
            let _ = fs::remove_file(path);
        }
        return None;
    };
    if i64::from(width) * i64::from(height) > MAX_PIXELS {
        warn_once(&DECODE_WARNED, "album art: image too large");
        return None;
    }
    let (w, h) = scaled(width, height, size);
    let pixbuf = match Pixbuf::from_file_at_scale(path, w, h, true) {
        Ok(pixbuf) => pixbuf,
        Err(e) => {
            warn_once(&DECODE_WARNED, &format!("album art: {e}"));
            return None;
        }
    };
    DECODE_WARNED.store(false, Ordering::Relaxed);
    Some(pixbuf)
}

/// Returns the cached file for `url`, downloading it first if needed.
fn fetch(url: &str) -> Option<PathBuf> {
    let dir = util::cache_dir().join("art");
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, url)?;
    let path = dir.join(name.as_str());
    if path.is_file() {
        // Refresh the mtime at most once an hour so pruning keeps recently shown art.
        let stale = path
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age > Duration::from_secs(3600));
        if stale {
            let _ = fs::File::options()
                .append(true)
                .open(&path)
                .and_then(|f| f.set_modified(SystemTime::now()));
        }
        return Some(path);
    }
    let bytes = util::http_agent()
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
        assert_eq!(source("data:image/png;base64,AAAA"), Some(Source::Data(vec![0, 0, 0])));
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
