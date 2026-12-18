//! Notification icons. Clients send them as raw pixels, files, theme names or a
//! desktop entry; theme names are checked right away, everything that needs
//! decoding runs on a worker thread, and the first source that works wins.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::gdk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::{gdk, gio, glib, prelude::*};

use super::service::{Notification, Notifications};

/// Decoded images are scaled down to this; cards show them at about 40 px, so this
/// still covers a scale factor of 2.
const MAX_SIZE: i32 = 96;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_RAW_SIDE: i32 = 4096;

pub enum Icon {
    Texture(gdk::Texture),
    Name(String),
}

pub enum IconState {
    Pending,
    /// Saved PNG on disk, decoded on demand when the notification centre opens.
    Deferred(PathBuf),
    Ready(Option<Icon>),
}

/// One place an icon may come from; the server lists them in priority order.
pub enum Source {
    Pixels(Raw),
    File(PathBuf),
    Name(String),
    DesktopEntry(String),
}

/// `(iiibiiay)` image data exactly as the client sent it.
pub struct Raw {
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
    bits: i32,
    channels: i32,
    bytes: glib::Bytes,
}

/// What the worker hands back: textures can only be made on the main thread.
enum Found {
    Pixels { width: i32, height: i32, stride: usize, alpha: bool, bytes: glib::Bytes },
    Name(String),
}

impl Source {
    /// The `image-data` / `icon_data` hints.
    pub fn raw(v: &glib::Variant) -> Option<Source> {
        if v.type_().as_str() != "(iiibiiay)" {
            return None;
        }
        let int = |i| v.child_value(i).get::<i32>();
        Some(Source::Pixels(Raw {
            width: int(0)?,
            height: int(1)?,
            stride: int(2)?,
            alpha: v.child_value(3).get::<bool>()?,
            bits: int(4)?,
            channels: int(5)?,
            bytes: v.child_value(6).data_as_bytes(),
        }))
    }

    /// `app_icon` and `image-path`: a `file://` URI, an absolute path or a theme name.
    pub fn path_or_name(s: &str) -> Option<Source> {
        let s = s.trim();
        if s.starts_with("file://") {
            return gio::File::for_uri(s).path().map(Source::File);
        }
        if s.starts_with('/') {
            return Some(Source::File(PathBuf::from(s)));
        }
        (!s.is_empty()).then(|| Source::Name(s.to_owned()))
    }

    /// The `desktop-entry` hint; the id becomes a file name, so it is kept to the
    /// characters desktop file ids use.
    pub fn desktop_entry(id: &str) -> Option<Source> {
        let id = id.strip_suffix(".desktop").unwrap_or(id);
        let ok = !id.is_empty()
            && id.len() <= 255
            && !id.starts_with('.')
            && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
        ok.then(|| Source::DesktopEntry(id.to_owned()))
    }
}

/// Keeps a restored icon on disk until a view needs to paint it.
pub fn defer(n: &Rc<Notification>, path: PathBuf) {
    *n.saved_icon.borrow_mut() = Some(path.clone());
    *n.icon.borrow_mut() = IconState::Deferred(path);
}

/// Decodes a deferred icon on a worker thread and notifies listeners once ready.
pub fn hydrate(service: &Rc<Notifications>, n: &Rc<Notification>) {
    let path = {
        let mut state = n.icon.borrow_mut();
        match &*state {
            IconState::Deferred(path) => {
                let path = path.clone();
                *state = IconState::Pending;
                path
            }
            _ => return,
        }
    };
    let (service, n) = (Rc::downgrade(service), Rc::downgrade(n));
    glib::spawn_future_local(async move {
        let found = gio::spawn_blocking(move || load(&path)).await;
        let (Some(service), Some(n)) = (service.upgrade(), n.upgrade()) else {
            return;
        };
        let icon = match found {
            Ok(Some(Found::Pixels { width, height, stride, alpha, bytes })) => {
                let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                Some(Icon::Texture(gdk::MemoryTexture::new(width, height, format, &bytes, stride).upcast()))
            }
            _ => None,
        };
        service.set_icon(&n, icon);
    });
}

/// Picks the icon of a new notification. A theme name settles it at once; otherwise
/// the notification starts `Pending` and the service gets the result later.
pub fn resolve(service: &Rc<Notifications>, n: &Rc<Notification>, sources: Vec<Source>) {
    let theme = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    let exists = move |name: &str| theme.as_ref().is_some_and(|t| t.has_icon(name));
    let sources: Vec<Source> = sources
        .into_iter()
        .filter(|s| !matches!(s, Source::Name(name) if !exists(name)))
        .collect();
    match sources.first() {
        None => *n.icon.borrow_mut() = IconState::Ready(None),
        Some(Source::Name(name)) => *n.icon.borrow_mut() = IconState::Ready(Some(Icon::Name(name.clone()))),
        Some(_) => {
            let (service, n) = (Rc::downgrade(service), Rc::downgrade(n));
            glib::spawn_future_local(async move {
                let found = gio::spawn_blocking(move || first_found(sources)).await;
                let (Some(service), Some(n)) = (service.upgrade(), n.upgrade()) else {
                    return;
                };
                let icon = match found {
                    Ok(Some(Found::Pixels { width, height, stride, alpha, bytes })) => {
                        let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                        Some(Icon::Texture(gdk::MemoryTexture::new(width, height, format, &bytes, stride).upcast()))
                    }
                    Ok(Some(Found::Name(name))) => exists(&name).then_some(Icon::Name(name)),
                    Ok(None) => None,
                    Err(_) => {
                        log::warn!("notification icon decoder panicked");
                        None
                    }
                };
                service.set_icon(&n, icon);
            });
        }
    }
}

fn first_found(sources: Vec<Source>) -> Option<Found> {
    sources.into_iter().find_map(|source| match source {
        Source::Pixels(raw) => raw.decode(),
        Source::File(path) => load(&path),
        Source::Name(name) => Some(Found::Name(name)),
        Source::DesktopEntry(id) => entry_icon(&id),
    })
}

impl Raw {
    fn decode(self) -> Option<Found> {
        let Raw { width, height, stride, alpha, bits, channels, bytes } = self;
        if !valid_raw(width, height, stride, alpha, bits, channels, bytes.len()) {
            log::debug!("image-data rejected: {width}x{height}, stride {stride}, {channels} channels of {bits} bits");
            return None;
        }
        let pixbuf = Pixbuf::from_bytes(&bytes, Colorspace::Rgb, alpha, 8, width, height, stride);
        found(&fit(square(pixbuf))?)
    }
}

/// Whether `(iiibiiay)` data describes rows that really fit in `len` bytes; a
/// malformed image must never make the decoder read past the buffer.
fn valid_raw(width: i32, height: i32, stride: i32, alpha: bool, bits: i32, channels: i32, len: usize) -> bool {
    let sides = (1..=MAX_RAW_SIDE).contains(&width) && (1..=MAX_RAW_SIDE).contains(&height);
    if !sides || bits != 8 || channels != if alpha { 4 } else { 3 } {
        return false;
    }
    let (Ok(stride), Ok(width), Ok(height)) =
        (usize::try_from(stride), usize::try_from(width), usize::try_from(height))
    else {
        return false;
    };
    let row = width * channels as usize;
    stride >= row
        && stride
            .checked_mul(height - 1)
            .and_then(|rows| rows.checked_add(row))
            .is_some_and(|needed| len >= needed)
}

fn load(path: &Path) -> Option<Found> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    // Four times the size: the short side of a wide picture still fills the square.
    let pixbuf = Pixbuf::from_file_at_scale(path, 4 * MAX_SIZE, 4 * MAX_SIZE, true)
        .map_err(|e| log::debug!("notification image {}: {e}", path.display()))
        .ok()?;
    found(&fit(square(pixbuf.apply_embedded_orientation().unwrap_or(pixbuf)))?)
}

/// The centre square of a picture: a screenshot or a photo fills the icon's place
/// instead of lying across it as a strip.
fn square(pixbuf: Pixbuf) -> Pixbuf {
    let (w, h) = (pixbuf.width(), pixbuf.height());
    let side = w.min(h);
    if w == h {
        return pixbuf;
    }
    pixbuf.new_subpixbuf((w - side) / 2, (h - side) / 2, side, side)
}

/// The `Icon=` of `<id>.desktop`, looked up like application launchers do.
fn entry_icon(id: &str) -> Option<Found> {
    let file = format!("{id}.desktop");
    let path = std::iter::once(glib::user_data_dir())
        .chain(glib::system_data_dirs())
        .map(|dir| dir.join("applications").join(&file))
        .find(|p| p.is_file())?;
    let entry = glib::KeyFile::new();
    entry.load_from_file(&path, glib::KeyFileFlags::NONE).ok()?;
    let icon = entry.string("Desktop Entry", "Icon").ok()?;
    match Source::path_or_name(&icon)? {
        Source::File(path) => load(&path),
        Source::Name(name) => Some(Found::Name(name)),
        _ => None,
    }
}

fn fit(pixbuf: Pixbuf) -> Option<Pixbuf> {
    let (w, h) = (pixbuf.width(), pixbuf.height());
    if w <= MAX_SIZE && h <= MAX_SIZE {
        return Some(pixbuf);
    }
    let scale = f64::from(MAX_SIZE) / f64::from(w.max(h));
    let side = |v: i32| ((f64::from(v) * scale).round() as i32).max(1);
    pixbuf.scale_simple(side(w), side(h), InterpType::Bilinear)
}

fn found(pixbuf: &Pixbuf) -> Option<Found> {
    let channels = if pixbuf.has_alpha() { 4 } else { 3 };
    if pixbuf.bits_per_sample() != 8 || pixbuf.n_channels() != channels {
        return None;
    }
    Some(Found::Pixels {
        width: pixbuf.width(),
        height: pixbuf.height(),
        stride: usize::try_from(pixbuf.rowstride()).ok()?,
        alpha: pixbuf.has_alpha(),
        bytes: pixbuf.read_pixel_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_image_bounds() {
        assert!(valid_raw(2, 2, 8, true, 8, 4, 16));
        assert!(valid_raw(2, 2, 6, false, 8, 3, 12));
        // The last row needs no padding.
        assert!(valid_raw(2, 2, 8, false, 8, 3, 14));
        assert!(!valid_raw(2, 2, 8, false, 8, 3, 13));
        assert!(!valid_raw(2, 2, 7, true, 8, 4, 64));
        assert!(!valid_raw(2, 2, 8, true, 8, 3, 64));
        assert!(!valid_raw(2, 2, 8, true, 16, 4, 64));
        assert!(!valid_raw(0, 2, 8, true, 8, 4, 64));
        assert!(!valid_raw(2, -1, 8, true, 8, 4, 64));
        assert!(!valid_raw(2, 2, -8, true, 8, 4, 64));
        assert!(!valid_raw(MAX_RAW_SIDE + 1, 1, i32::MAX, true, 8, 4, usize::MAX));
        assert!(!valid_raw(4, MAX_RAW_SIDE, i32::MAX, true, 8, 4, 1 << 20));
    }

    #[test]
    fn desktop_entry_ids() {
        assert!(matches!(Source::desktop_entry("org.gnome.Nautilus"), Some(Source::DesktopEntry(id)) if id == "org.gnome.Nautilus"));
        assert!(matches!(Source::desktop_entry("firefox.desktop"), Some(Source::DesktopEntry(id)) if id == "firefox"));
        for bad in ["", ".hidden", "../etc/passwd", "a/b", "a b"] {
            assert!(Source::desktop_entry(bad).is_none(), "{bad}");
        }
    }
}
