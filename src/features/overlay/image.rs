//! "Floating image": a picture or an animation (`[overlay] floating_image`, a
//! file or a URL, downloaded once into the cache); the wheel scales it.

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::{gdk, gdk_pixbuf, gio, glib, prelude::*};

use crate::util;

const HINT: &str = m!("Choose an image in the settings,\nin the “Widgets” section");

pub fn build(source: &str, scale: f64, on_scale: impl Fn(f64) + 'static) -> gtk::Widget {
    let root = gtk::Box::builder().css_classes(["overlay-image"]).build();
    let source = source.trim();
    if source.is_empty() {
        root.append(&hint(crate::i18n::tr(HINT)));
        return root.upcast();
    }
    let picture = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Fill).build();
    root.append(&picture);
    let image = Rc::new(Image { picture, size: Cell::new((0, 0)), scale: Cell::new(scale), iter: RefCell::default(), timer: RefCell::default() });

    // Hold a strong ref in the scroll controller (attached to `root`, which never
    // references `root` back) so `Image` lives as long as the widget instead of
    // dropping at the end of `build()`.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let img_scroll = image.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let scale = ((img_scroll.scale.get() - dy * 0.1) * 100.0).round() / 100.0;
        img_scroll.scale.set(scale.clamp(0.1, 5.0));
        img_scroll.resize();
        on_scale(img_scroll.scale.get());
        glib::Propagation::Stop
    });
    root.add_controller(scroll);
    let weak = Rc::downgrade(&image);
    root.connect_map(move |_| {
        if let Some(image) = weak.upgrade() {
            image.step();
        }
    });
    let weak = Rc::downgrade(&image);
    root.connect_unmap(move |_| {
        if let Some(image) = weak.upgrade() {
            if let Some(id) = image.timer.take() {
                id.remove();
            }
            if image.iter.borrow().is_some() {
                image.picture.set_paintable(gdk::Paintable::NONE);
            }
        }
    });

    if source.starts_with("http://") || source.starts_with("https://") {
        download(source, root.clone(), image);
    } else {
        let path = source.strip_prefix("~/").map(|p| glib::home_dir().join(p)).unwrap_or_else(|| PathBuf::from(source));
        image.load(&path, &root);
    }
    root.upcast()
}

fn hint(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).justify(gtk::Justification::Center).hexpand(true).css_classes(["dim"]).build()
}

/// Once per URL; the root keeps the image alive until it arrives.
fn download(url: &str, root: gtk::Box, image: Rc<Image>) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    let dir = util::cache_dir().join("overlay");
    let file = dir.join(format!("{:016x}", hasher.finish()));
    if file.exists() {
        return image.load(&file, &root);
    }
    let _ = std::fs::create_dir_all(&dir);
    let part = file.with_extension("part");
    let argv = [
        "curl",
        "-fsSL",
        "--max-time",
        "60",
        "--max-filesize",
        "26214400",
        "-o",
        &part.to_string_lossy(),
        url,
    ]
    .map(std::ffi::OsString::from);
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
    let child = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDERR_SILENCE) {
        Ok(child) => child,
        Err(e) => {
            log::warn!("overlay: curl: {e}");
            root.remove(&image.picture);
            return root.append(&hint(t!("Could not download the image")));
        }
    };
    child.wait_check_async(None::<&gio::Cancellable>, move |result| {
        if result.is_ok() && std::fs::rename(&part, &file).is_ok() {
            image.load(&file, &root);
        } else {
            let _ = std::fs::remove_file(&part);
            root.remove(&image.picture);
            root.append(&hint(t!("Could not download the image")));
        }
    });
}

struct Image {
    picture: gtk::Picture,
    size: Cell<(i32, i32)>,
    scale: Cell<f64>,
    iter: RefCell<Option<gdk_pixbuf::PixbufAnimationIter>>,
    timer: RefCell<Option<glib::SourceId>>,
}

fn texture(pixbuf: &gdk_pixbuf::Pixbuf) -> gdk::Texture {
    let format = if pixbuf.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    gdk::MemoryTexture::new(pixbuf.width(), pixbuf.height(), format, &pixbuf.read_pixel_bytes(), pixbuf.rowstride() as usize)
        .upcast()
}

enum Loaded {
    Static { orig_w: i32, orig_h: i32, pixels: glib::Bytes, w: i32, h: i32, stride: usize, alpha: bool },
    Animated,
}

const MAX_STATIC_W: i32 = 1920;
const MAX_STATIC_H: i32 = 1080;

fn decode_file(path: &Path) -> Result<Loaded, String> {
    if let Some((fmt, orig_w, orig_h)) = gdk_pixbuf::Pixbuf::file_info(path)
        && orig_w > 0
        && orig_h > 0
        && !matches!(fmt.name().as_deref(), Some("gif" | "webp"))
    {
        let pixbuf = if orig_w > MAX_STATIC_W || orig_h > MAX_STATIC_H {
            gdk_pixbuf::Pixbuf::from_file_at_scale(path, MAX_STATIC_W, MAX_STATIC_H, true)
        } else {
            gdk_pixbuf::Pixbuf::from_file(path)
        }
        .map_err(|e| e.to_string())?;
        return Ok(Loaded::Static {
            orig_w,
            orig_h,
            w: pixbuf.width(),
            h: pixbuf.height(),
            stride: pixbuf.rowstride() as usize,
            alpha: pixbuf.has_alpha(),
            pixels: pixbuf.read_pixel_bytes(),
        });
    }
    let animation = gdk_pixbuf::PixbufAnimation::from_file(path).map_err(|e| e.to_string())?;
    if !animation.is_static_image() {
        return Ok(Loaded::Animated);
    }
    let (orig_w, orig_h) = (animation.width(), animation.height());
    let pixbuf = if orig_w > MAX_STATIC_W || orig_h > MAX_STATIC_H {
        drop(animation);
        gdk_pixbuf::Pixbuf::from_file_at_scale(path, MAX_STATIC_W, MAX_STATIC_H, true).map_err(|e| e.to_string())?
    } else {
        animation.static_image().ok_or_else(|| "missing static image".to_owned())?
    };
    Ok(Loaded::Static {
        orig_w,
        orig_h,
        w: pixbuf.width(),
        h: pixbuf.height(),
        stride: pixbuf.rowstride() as usize,
        alpha: pixbuf.has_alpha(),
        pixels: pixbuf.read_pixel_bytes(),
    })
}

impl Image {
    fn load(self: &Rc<Self>, path: &Path, root: &gtk::Box) {
        let path = path.to_path_buf();
        let weak = Rc::downgrade(self);
        let root_weak = root.downgrade();
        glib::spawn_future_local(async move {
            let decode_path = path.clone();
            let result = gio::spawn_blocking(move || decode_file(&decode_path)).await;
            let (Some(this), Some(root)) = (weak.upgrade(), root_weak.upgrade()) else { return };
            match result {
                Ok(Ok(Loaded::Static { orig_w, orig_h, pixels, w, h, stride, alpha })) => {
                    this.size.set((orig_w, orig_h));
                    this.resize();
                    let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                    let tex: gdk::Texture = gdk::MemoryTexture::new(w, h, format, &pixels, stride).upcast();
                    this.picture.set_paintable(Some(&tex));
                }
                Ok(Ok(Loaded::Animated)) => match gdk_pixbuf::PixbufAnimation::from_file(&path) {
                    Ok(animation) => {
                        this.size.set((animation.width(), animation.height()));
                        this.resize();
                        this.iter.replace(Some(animation.iter(Some(SystemTime::now()))));
                        if this.picture.is_mapped() {
                            this.step();
                        }
                    }
                    Err(e) => {
                        log::warn!("overlay: {}: {e}", path.display());
                        root.remove(&this.picture);
                        root.append(&hint(t!("Could not open the image")));
                    }
                },
                Ok(Err(e)) => {
                    log::warn!("overlay: {}: {e}", path.display());
                    root.remove(&this.picture);
                    root.append(&hint(t!("Could not open the image")));
                }
                Err(_) => {
                    root.remove(&this.picture);
                    root.append(&hint(t!("Could not open the image")));
                }
            }
        });
    }

    fn resize(&self) {
        let (w, h) = self.size.get();
        let s = self.scale.get();
        self.picture.set_size_request((w as f64 * s).round().max(1.0) as i32, (h as f64 * s).round().max(1.0) as i32);
    }

    /// Shows the current frame and waits for the next one.
    fn step(self: &Rc<Self>) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        let delay = {
            let iter = self.iter.borrow();
            let Some(iter) = iter.as_ref() else { return };
            iter.advance(SystemTime::now());
            self.picture.set_paintable(Some(&texture(&iter.pixbuf())));
            iter.delay_time()
        };
        let Some(delay) = delay else { return };
        let weak = Rc::downgrade(self);
        self.timer.replace(Some(glib::timeout_add_local_once(delay.max(Duration::from_millis(20)), move || {
            if let Some(image) = weak.upgrade() {
                image.timer.take();
                image.step();
            }
        })));
    }
}
