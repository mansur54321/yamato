//! Previews for the wallpaper grid: the freedesktop "large" thumbnail
//! (`~/.cache/thumbnails/large/<md5 of the file URI>.png`, as ii's thumbgen
//! writes them), made and saved here when missing or stale, then cropped to the
//! cell's shape. Two worker threads take the requests; one for a cell that has
//! scrolled away by then is skipped.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use gtk::{gdk, gdk_pixbuf::Pixbuf, glib};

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
    pub fn texture(self) -> gdk::Texture {
        let format = if self.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
        gdk::MemoryTexture::new(self.width, self.height, format, &self.bytes, self.stride).into()
    }
}

pub enum Outcome {
    Done(Decoded),
    Failed,
    Skipped,
}

pub struct Loader {
    jobs: async_channel::Sender<String>,
    /// Paths shown by a cell right now.
    wanted: Arc<Mutex<HashSet<String>>>,
    /// Requested and not answered yet.
    pending: std::cell::RefCell<HashSet<String>>,
}

impl Loader {
    /// `shape` is the (width, height) previews are cropped to.
    pub fn new(shape: (i32, i32)) -> (Self, async_channel::Receiver<(String, Outcome)>) {
        let (jobs, queue) = async_channel::unbounded::<String>();
        let (done, results) = async_channel::unbounded();
        let wanted: Arc<Mutex<HashSet<String>>> = Arc::default();
        for _ in 0..WORKERS {
            let (queue, done, wanted) = (queue.clone(), done.clone(), wanted.clone());
            std::thread::spawn(move || {
                while let Ok(path) = queue.recv_blocking() {
                    let still = wanted.lock().map(|w| w.contains(&path)).unwrap_or(false);
                    let outcome = if !still {
                        Outcome::Skipped
                    } else {
                        preview(Path::new(&path), shape).map_or(Outcome::Failed, Outcome::Done)
                    };
                    if done.send_blocking((path, outcome)).is_err() {
                        break;
                    }
                }
            });
        }
        (Self { jobs, wanted, pending: Default::default() }, results)
    }

    /// Marks `path` as on screen and queues it; false if it was queued already.
    pub fn want(&self, path: &str) -> bool {
        if let Ok(mut w) = self.wanted.lock() {
            w.insert(path.to_owned());
        }
        if !self.pending.borrow_mut().insert(path.to_owned()) {
            return false;
        }
        self.jobs.try_send(path.to_owned()).is_ok()
    }

    pub fn unwant(&self, path: &str) {
        if let Ok(mut w) = self.wanted.lock() {
            w.remove(path);
        }
    }

    /// A result for `path` arrived.
    pub fn answered(&self, path: &str) {
        self.pending.borrow_mut().remove(path);
    }
}

fn mtime(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs())
}

pub fn thumbnail_path(uri: &str) -> PathBuf {
    let md5 = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri).unwrap_or_default();
    glib::user_cache_dir().join("thumbnails/large").join(format!("{md5}.png"))
}

fn preview(path: &Path, shape: (i32, i32)) -> Option<Decoded> {
    let uri = glib::filename_to_uri(path, None).ok()?;
    let mtime = mtime(path)?;
    let cached = thumbnail_path(&uri);
    let fresh = Pixbuf::from_file(&cached)
        .ok()
        .filter(|p| p.option("tEXt::Thumb::MTime").is_none_or(|m| m.as_str() == mtime.to_string()));
    let pixbuf = match fresh {
        Some(p) => p,
        None => make(path, &uri, mtime, &cached)?,
    };
    let pixbuf = crop(&pixbuf, shape)?;
    Some(Decoded {
        bytes: pixbuf.read_pixel_bytes(),
        width: pixbuf.width(),
        height: pixbuf.height(),
        stride: pixbuf.rowstride() as usize,
        alpha: pixbuf.has_alpha(),
    })
}

/// Scales the image into 256 × 256 and saves it as the spec says: with its URI and
/// mtime, through a temporary file.
fn make(path: &Path, uri: &str, mtime: u64, cached: &Path) -> Option<Pixbuf> {
    let (_, width, height) = Pixbuf::file_info(path)?;
    if i64::from(width) * i64::from(height) > MAX_PIXELS {
        return None;
    }
    let pixbuf = Pixbuf::from_file_at_scale(path, SIZE.min(width), SIZE.min(height), true).ok()?;
    let dir = cached.parent()?;
    if std::fs::create_dir_all(dir).is_ok() {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = cached.with_extension(format!("yamato-{}-{seq}.tmp", std::process::id()));
        let mtime = mtime.to_string();
        let options = [("tEXt::Thumb::URI", uri), ("tEXt::Thumb::MTime", mtime.as_str())];
        match pixbuf.savev(&tmp, "png", &options) {
            Ok(()) => {
                let _ = std::fs::rename(&tmp, cached);
            }
            Err(e) => {
                log::debug!("wallpaper: thumbnail {}: {e}", cached.display());
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
    Some(pixbuf)
}

/// The centre of `pixbuf` in the cell's aspect ratio (PreserveAspectCrop), so the
/// picture's natural height never stretches a grid row.
fn crop(pixbuf: &Pixbuf, (w, h): (i32, i32)) -> Option<Pixbuf> {
    let (pw, ph) = (pixbuf.width(), pixbuf.height());
    let (cw, ch) = if i64::from(pw) * i64::from(h) > i64::from(ph) * i64::from(w) {
        ((ph * w / h).max(1), ph)
    } else {
        (pw, (pw * h / w).max(1))
    };
    pixbuf.new_subpixbuf((pw - cw) / 2, (ph - ch) / 2, cw, ch).copy()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_name_is_md5_of_uri() {
        // `echo -n file:///tmp/a.png | md5sum`
        let path = thumbnail_path("file:///tmp/a.png");
        assert_eq!(path.file_name().unwrap(), "a04bfd79b77efaccf5f6adb271b86f1e.png");
    }
}
