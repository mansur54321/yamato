//! "Floating image": a picture or an animation (`[overlay] floating_image`, a
//! file or a URL, downloaded once into the cache); the wheel scales it.

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::{gdk, gdk_pixbuf, gio, glib, prelude::*};

use crate::util;

const HINT: &str = "Set [overlay] floating_image in config.toml\nto a file or a URL";

pub fn build(source: &str, scale: f64, on_scale: impl Fn(f64) + 'static) -> gtk::Widget {
    let root = gtk::Box::builder().css_classes(["overlay-image"]).build();
    let source = source.trim();
    if source.is_empty() {
        root.append(&hint(HINT));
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
        if let Some(image) = weak.upgrade()
            && let Some(id) = image.timer.take()
        {
            id.remove();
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
            return root.append(&hint("Could not download the image"));
        }
    };
    child.wait_check_async(None::<&gio::Cancellable>, move |result| {
        if result.is_ok() && std::fs::rename(&part, &file).is_ok() {
            image.load(&file, &root);
        } else {
            let _ = std::fs::remove_file(&part);
            root.remove(&image.picture);
            root.append(&hint("Could not download the image"));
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

impl Image {
    fn load(self: &Rc<Self>, path: &Path, root: &gtk::Box) {
        let animation = match gdk_pixbuf::PixbufAnimation::from_file(path) {
            Ok(a) => a,
            Err(e) => {
                log::warn!("overlay: {}: {e}", path.display());
                root.remove(&self.picture);
                return root.append(&hint("Could not open the image"));
            }
        };
        self.size.set((animation.width(), animation.height()));
        self.resize();
        if animation.is_static_image() {
            if let Some(pixbuf) = animation.static_image() {
                self.picture.set_paintable(Some(&texture(&pixbuf)));
            }
            return;
        }
        self.iter.replace(Some(animation.iter(Some(SystemTime::now()))));
        if self.picture.is_mapped() {
            self.step();
        }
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
