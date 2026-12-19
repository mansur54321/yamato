//! Styles. A style is a directory `styles/<name>/` with `style.css` (GTK CSS on top
//! of `base.css` and the features' stylesheets), an optional `meta.toml`, and
//! optional files for the rest of the desktop. Switching swaps CSS providers in
//! place (no widget is rebuilt), rewrites `~/.config/yamato/current/` (niri reloads
//! it by itself), recolours open kitty windows and fades the wallpaper. After a
//! switch `~/.config/yamato/on-style <name>` runs if it exists, for what yamato
//! does not drive itself (a Hyprland reload, another wallpaper daemon).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, gio, glib, prelude::*};
use serde::Deserialize;

use crate::anim::{self, MotionSet};
use crate::features;
use crate::util::{self, Subscribers};

const BASE_CSS: &str = include_str!("../styles/base.css");
const DEFAULT_STYLE: &str = "yuki";

/// Files a style may ship and their names in `current/`. `@STYLE_DIR@` in them is
/// replaced with the style's absolute path.
const EXPORTS: [(&str, &str); 6] = [
    ("niri.kdl", "niri.kdl"),
    ("kitty.conf", "kitty-colors.conf"),
    ("fuzzel.ini", "fuzzel.ini"),
    ("hyprlock.conf", "hyprlock.conf"),
    // The paper styles' lock for their own sheets; yamato-lock picks between the two.
    ("paperlock.conf", "paperlock.conf"),
    ("hyprland.lua", "hyprland.lua"),
];

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Meta {
    pub title: String,
    /// Glyph for the bar's style badge (雪, 魔…).
    pub emblem: String,
    /// Relative to the style directory, or absolute, or `~/…`.
    pub wallpaper: Option<PathBuf>,
    /// A successful selection belongs to one style, independently of its album.
    #[serde(skip)]
    pub chosen: Option<PathBuf>,
    /// awww transition type (fade, wipe, grow, wave…).
    pub transition: String,
    /// Seconds.
    pub transition_duration: f32,
    /// Corner radius of panels and the OSD, px; also exported as `--radius`.
    pub radius: f32,
    /// Corner radius of the bar, px; also exported as `--bar-radius`.
    pub bar_radius: f32,
    /// matugen colours (quickshell ii's `generated/colors.json`), exported as
    /// `--m3-<key>` (`surface_container` → `--m3-surface-container`) and reloaded
    /// whenever the file changes, e.g. on a new wallpaper.
    pub material: Option<PathBuf>,
    pub motion: MotionSet,
    /// A vertical workspace rail and a separate desktop layer.
    pub rail: bool,
    /// Three floating groups across the top with a clock and player below.
    pub split: bool,
    /// Use the ii widget groups even when the shell last showed a Yamato bar.
    pub ii_bar: bool,
    /// A small ASCII cat in the ii bar.
    pub cat: bool,
    /// A string of twinkling bulbs under the bar (features/winter).
    pub garland: bool,
    /// Light snow over the wallpaper, under the windows (features/winter).
    pub snow: bool,
    /// Soft out-of-focus lights over the wallpaper that drift with the pointer.
    pub bokeh: bool,
    /// A directory of parallax sheets (`<scene>.far.png` + `<scene>.near.png`)
    /// that the paper feature draws as a live wallpaper; resolved like `wallpaper`.
    pub sheets: Option<PathBuf>,
    /// The style's day or night twin; middle click on the style badge switches to it
    /// (without one the click opens the picker, which right click always does).
    pub pair: Option<String>,
    /// A live wallpaper of clips and pictures around a turning apple (features/scene).
    pub scene: Option<Scene>,
}

/// What features/scene shows: slides that follow one another.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    /// Seconds a picture stays; a clip stays for its own length.
    pub every: f32,
    /// Height of the characters, px.
    pub cell: f32,
    /// An apple of characters turning in the middle.
    pub apple: bool,
    /// Black feathers drifting down.
    pub feathers: bool,
    pub slides: Vec<Slide>,
}

impl Default for Scene {
    fn default() -> Self {
        Self { every: 45.0, cell: 10.0, apple: true, feathers: true, slides: Vec::new() }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Slide {
    /// A picture or a clip (played once through, without sound); resolved like `wallpaper`.
    pub image: Option<PathBuf>,
    pub video: Option<PathBuf>,
    /// The part of the clip this slide is, seconds into it; to its end when
    /// `to` is not given. Slides that share a clip and follow one another in it
    /// are played through without a break.
    pub from: f32,
    pub to: Option<f32>,
    /// Drawn in characters instead of pixels.
    pub ascii: bool,
    /// Starts in pixels and is rewritten into characters partway through its time.
    pub sweep: bool,
    /// Which part stays when the screen is wider than the slide: 0 the top, 1 the bottom.
    pub focus: f32,
    /// The apple over this slide has a bite out of it.
    pub bitten: bool,
    /// The scene's `apple`, for this slide alone. Over a slide without it the
    /// apple is gone: it falls away as the slide comes and is dropped in again
    /// for the next that has it.
    pub apple: Option<bool>,
    /// Where the apple rests over this slide, parts of the screen across and
    /// down, and how large it is next to its usual size. Between two slides it
    /// flies from the one place to the other, alone in the dark.
    pub apple_at: [f32; 2],
    pub apple_size: f32,
    /// This slide comes through the apple: it grows over the whole screen and
    /// the slide is seen through its red, which clears.
    pub through: bool,
}

impl Default for Slide {
    fn default() -> Self {
        Self {
            image: None,
            video: None,
            from: 0.0,
            to: None,
            ascii: false,
            sweep: false,
            focus: 0.5,
            bitten: false,
            apple: None,
            apple_at: [0.5, 0.5],
            apple_size: 1.0,
            through: false,
        }
    }
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            title: String::new(),
            emblem: String::new(),
            wallpaper: None,
            chosen: None,
            transition: "fade".into(),
            transition_duration: 0.8,
            radius: 12.0,
            bar_radius: 0.0,
            material: None,
            motion: MotionSet::default(),
            rail: false,
            split: false,
            ii_bar: false,
            cat: false,
            garland: false,
            snow: false,
            bokeh: false,
            sheets: None,
            pair: None,
            scene: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Bar,
    Ii,
    Rail,
    Split,
}

impl Layout {
    pub fn has_desktop(self) -> bool {
        matches!(self, Self::Rail | Self::Split)
    }
}

impl Meta {
    pub fn show_desktop(&self) -> bool {
        self.layout() != Layout::Ii && !self.live()
            && crate::config::section::<features::BarConfig>("bar").desktop.unwrap_or(true)
    }

    pub fn has_live(&self) -> bool {
        self.sheets.is_some() || self.scene.as_ref().is_some_and(|scene| !scene.slides.is_empty())
    }

    pub fn live(&self) -> bool {
        self.has_live() && self.chosen.is_none()
    }

    pub fn background(&self) -> Option<PathBuf> {
        self.chosen.as_ref().or(self.wallpaper.as_ref()).filter(|p| p.is_file()).cloned()
    }

    pub fn layout(&self) -> Layout {
        if self.split { Layout::Split } else if self.rail { Layout::Rail }
        else if self.ii_bar { Layout::Ii } else { Layout::Bar }
    }
}

pub struct StyleManager {
    display: gdk::Display,
    base: gtk::CssProvider,
    last_base: RefCell<String>,
    vars: gtk::CssProvider,
    style: gtk::CssProvider,
    preview: RefCell<Option<gtk::CssProvider>>,
    preview_cache: RefCell<HashMap<String, gtk::CssProvider>>,
    preview_cat: Cell<Option<bool>>,
    current: RefCell<String>,
    meta: RefCell<Rc<Meta>>,
    material_monitor: RefCell<Option<gio::FileMonitor>>,
    changed: Subscribers<str>,
}

thread_local! {
    /// Bumped by every wallpaper request so a stale retry never wins.
    static WALLPAPER_REQUEST: Cell<u64> = const { Cell::new(0) };
    static WALLPAPER_JOB: RefCell<Option<gio::Subprocess>> = const { RefCell::new(None) };
}

/// A large JPEG can still be decoding in the old awww client when the next
/// theme is ready. End only that client, never the shared daemon.
pub(crate) fn cancel_background_job() {
    WALLPAPER_REQUEST.with(|r| r.set(r.get().wrapping_add(1)));
    if let Some(old) = WALLPAPER_JOB.with(RefCell::take) {
        old.force_exit();
    }
}

impl StyleManager {
    pub fn new(display: &gdk::Display) -> Self {
        let manager = Self {
            display: display.clone(),
            base: gtk::CssProvider::new(),
            last_base: RefCell::new(BASE_CSS.to_owned()),
            vars: gtk::CssProvider::new(),
            style: gtk::CssProvider::new(),
            preview: RefCell::default(),
            preview_cache: RefCell::default(),
            preview_cat: Cell::new(None),
            current: RefCell::new(String::new()),
            meta: RefCell::new(Rc::new(Meta::default())),
            material_monitor: RefCell::default(),
            changed: Subscribers::default(),
        };
        for (provider, what, priority) in [
            (&manager.base, "base.css", 100),
            (&manager.vars, "meta", 102),
            (&manager.style, "style.css", 103),
        ] {
            provider.connect_parsing_error(move |_, section, error| {
                log::warn!("{what}: {}: {error}", section.to_str());
            });
            gtk::style_context_add_provider_for_display(
                display,
                provider,
                gtk::STYLE_PROVIDER_PRIORITY_USER + priority,
            );
        }
        manager.base.load_from_string(BASE_CSS);
        // Feature stylesheets never change; concatenate them into one provider to
        // keep GtkStyleCascade shallow (1 provider instead of 22).
        let mut combined = String::with_capacity(
            features::CSS.iter().map(|(_, c)| c.len() + 32).sum(),
        );
        for (name, css) in features::CSS {
            combined.push_str("/* feature: ");
            combined.push_str(name);
            combined.push_str(" */\n");
            combined.push_str(css);
            combined.push('\n');
        }
        let features_provider = gtk::CssProvider::new();
        features_provider.connect_parsing_error(move |_, section, error| {
            log::warn!("features.css: {}: {error}", section.to_str());
        });
        features_provider.load_from_string(&combined);
        gtk::style_context_add_provider_for_display(
            display,
            &features_provider,
            gtk::STYLE_PROVIDER_PRIORITY_USER + 101,
        );
        manager
    }

    /// Applies the saved style, else the default one, else any that loads.
    pub fn apply_startup(&self) {
        let saved = std::fs::read_to_string(state_file())
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let mut candidates: Vec<String> = saved.into_iter().collect();
        candidates.push(DEFAULT_STYLE.into());
        candidates.extend(self.list());
        for name in candidates {
            match self.load(&name, true) {
                Ok(()) => return,
                Err(e) => log::warn!("{e}"),
            }
        }
        log::error!("no usable style in {}", styles_dir().display());
    }

    pub fn apply(&self, name: &str) -> Result<(), String> {
        self.load(name, false)
    }

    /// Steps `step` places through `list()` from the current style. A style that fails
    /// to load is skipped for the next one in the same direction, up to the current
    /// style again. Returns the new style's name.
    pub fn cycle(&self, step: i32) -> Result<String, String> {
        let list = self.list();
        if list.is_empty() {
            return Err(format!("no styles in {}", styles_dir().display()));
        }
        let current = self.current();
        let n = list.len() as i32;
        let from = list.iter().position(|s| *s == current);
        let mut error = None;
        for k in 0..n {
            let i = match from {
                Some(i) => (i as i32 + step + k * step.signum()).rem_euclid(n) as usize,
                None => k as usize,
            };
            if Some(i) == from {
                break;
            }
            match self.apply(&list[i]) {
                Ok(()) => return Ok(list[i].clone()),
                Err(e) => {
                    log::warn!("{e}");
                    error = Some(e);
                }
            }
        }
        match error {
            Some(e) => Err(e),
            None => Ok(current),
        }
    }

    pub fn current(&self) -> String {
        self.current.borrow().clone()
    }

    /// Called after the wallpaper helper succeeded. A late download must never
    /// be recorded against whichever style happens to be active now.
    pub fn remember(&self, name: &str, image: Option<&Path>) -> Result<(), String> {
        if self.current() != name || name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(t!("The style has already changed").into());
        }
        let mut meta = self.meta();
        let was_live = meta.live();
        let value = match image {
            Some(p) if p.is_absolute() && p.is_file() => p.to_str().ok_or(t!("Invalid file name"))?,
            Some(_) => return Err(t!("Image not found").into()),
            None if meta.has_live() => "@live",
            None => return Err(t!("This style has no live scene").into()),
        };
        if !util::is_test() || util::may_own_bus_names() {
            util::write_atomic(&background_file(name), value.as_bytes()).map_err(|e| e.to_string())?;
        }
        Rc::make_mut(&mut meta).chosen = image.map(Path::to_owned);
        cancel_background_job();
        let live = meta.live();
        if meta.split {
            load_vars(&self.vars, &shape(&meta), None);
        }
        self.meta.replace(meta);
        if live != was_live {
            self.changed.emit(name);
        }
        Ok(())
    }

    /// Styles available on disk (directories with a `style.css`, except hidden ones,
    /// which `load` refuses), sorted.
    pub fn list(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(styles_dir()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().join("style.css").is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    pub fn meta(&self) -> Rc<Meta> {
        self.meta.borrow().clone()
    }

    /// Called after every switch with the new style's name.
    pub fn connect_changed(&self, f: impl Fn(&str) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    /// Draw a candidate with the actual stylesheets. Keep the live providers
    /// intact so Escape also works if their files change or disappear.
    pub fn preview(&self, name: &str, meta: &Meta) -> Result<(), String> {
        let provider = if let Some(cached) = self.preview_cache.borrow().get(name) {
            cached.clone()
        } else {
            let dir = styles_dir().join(name);
            let css = read_css(name, &dir)?;
            let material = meta.material.as_deref().map(|p| material_vars(&resolve(&dir, p))).unwrap_or_default();
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&format!("window {{ {}{material} }}\n{css}", shape(meta)));
            self.preview_cache.borrow_mut().insert(name.to_owned(), provider.clone());
            provider
        };
        self.preview_cat.set(Some(meta.cat));
        anim::set_motion(name, meta.motion);
        crate::widgets::set_square_corners(meta.radius <= 0.);
        if let Some(old) = self.preview.replace(Some(provider.clone())) {
            gtk::style_context_remove_provider_for_display(&self.display, &old);
        } else {
            gtk::style_context_remove_provider_for_display(&self.display, &self.style);
            gtk::style_context_remove_provider_for_display(&self.display, &self.vars);
        }
        gtk::style_context_add_provider_for_display(&self.display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER + 103);
        Ok(())
    }

    pub fn end_preview(&self) {
        self.preview_cat.set(None);
        self.preview_cache.borrow_mut().clear();
        if let Some(old) = self.preview.take() {
            let meta = self.meta();
            anim::set_motion(&self.current.borrow(), meta.motion);
            crate::widgets::set_square_corners(meta.radius <= 0.);
            gtk::style_context_remove_provider_for_display(&self.display, &old);
            for (provider, priority) in [(&self.vars, 102), (&self.style, 103)] {
                gtk::style_context_add_provider_for_display(&self.display, provider, gtk::STYLE_PROVIDER_PRIORITY_USER + priority);
            }
        }
    }

    pub fn show_cat(&self) -> bool {
        self.preview_cat.get().unwrap_or_else(|| self.meta().cat)
    }

    fn load(&self, name: &str, startup: bool) -> Result<(), String> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(format!("bad style name `{name}`"));
        }
        let dir = styles_dir().join(name);
        let css = read_css(name, &dir)?;
        let meta = read_meta(name)?;
        self.end_preview();
        // base.css next to the styles wins over the built-in copy, for live editing.
        // Only reload when the content actually changed so style switches avoid a
        // redundant full-tree style recomputation.
        let base = std::fs::read_to_string(styles_dir().join("base.css"))
            .unwrap_or_else(|_| BASE_CSS.to_owned());
        if *self.last_base.borrow() != base {
            self.base.load_from_string(&base);
            *self.last_base.borrow_mut() = base;
        }
        let material = meta.material.as_deref().map(|p| resolve(&dir, p));
        let shape = shape(&meta);
        load_vars(&self.vars, &shape, material.as_deref());
        self.material_monitor.replace(material.and_then(|path| {
            let monitor = gio::File::for_path(&path)
                .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                .map_err(|e| log::warn!("watch {}: {e}", path.display()))
                .ok()?;
            let vars = self.vars.clone();
            let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
            monitor.connect_changed(move |_, _, _, event| {
                if matches!(
                    event,
                    gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::Created | gio::FileMonitorEvent::MovedIn
                ) {
                    if let Some(id) = pending.borrow_mut().take() {
                        id.remove();
                    }
                    let (vars, shape, path, slot) = (vars.clone(), shape.clone(), path.clone(), pending.clone());
                    *pending.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(120), move || {
                        slot.borrow_mut().take();
                        load_vars(&vars, &shape, Some(&path));
                    }));
                }
            });
            Some(monitor)
        }));
        self.style.load_from_string(&css);
        anim::set_motion(name, meta.motion);
        crate::widgets::set_square_corners(meta.radius <= 0.0);

        if !util::is_test() {
            let current = util::config_dir().join("current");
            export(&dir, &current);
            recolor_kitty(&current.join("kitty-colors.conf"));
            if let Err(e) = util::write_atomic(&state_file(), name.as_bytes()) {
                log::warn!("cannot save the style name: {e}");
            }
        } else if let Some(current) = std::env::var_os("YAMATO_TEST_CURRENT") {
            // The nested test niri includes this copy, so a style's niri.kdl shows there.
            export(&dir, Path::new(&current));
        }
        let wallpaper = meta.background().or_else(|| {
            if meta.wallpaper.is_none() && !meta.has_live() { user_wallpaper() } else { None }
        });
        // Even a style that paints its own sheets supersedes a pending retry.
        cancel_background_job();
        if let Some(path) = wallpaper.filter(|p| p.is_file() && glib::find_program_in_path("awww").is_some()) {
            let fps = refresh_hz(&self.display);
            if startup && meta.chosen.is_none() {
                let output = self.display.monitors().iter::<gdk::Monitor>().flatten().find_map(|m| m.connector());
                restore_wallpaper(path, output, fps, 40);
            } else {
                set_wallpaper(&path, &meta.transition, meta.transition_duration, fps);
            }
        }

        if !startup && !util::is_test() {
            let hook = util::config_dir().join("on-style");
            if hook.is_file() {
                util::spawn_argv(&[&hook.to_string_lossy(), name]);
            }
        }

        *self.current.borrow_mut() = name.to_owned();
        *self.meta.borrow_mut() = Rc::new(meta);
        log::info!("style: {name}");
        self.changed.emit(name);
        Ok(())
    }
}

fn read_css(name: &str, dir: &Path) -> Result<String, String> {
    let mut css = std::fs::read_to_string(dir.join("style.css"))
        .map_err(|e| format!("style `{name}`: {}: {e}", dir.join("style.css").display()))?;
    // Further *.css files of the style follow style.css in name order.
    // Skip `gtk.css`, which is exported to ~/.config/gtk-{3,4}.0 for other apps.
    let mut extra: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "css")
                && !p.ends_with("style.css")
                && !p.ends_with("gtk.css")
        })
        .collect();
    extra.sort();
    for path in extra {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                css.push('\n');
                css.push_str(&text);
            }
            Err(e) => log::warn!("style `{name}`: {}: {e}", path.display()),
        }
    }
    // load_from_string has no base URL. Resolve a theme's local artwork
    // independently of the service's current directory.
    if css.contains("@STYLE_URI@") && let Ok(uri) = glib::filename_to_uri(dir, None) {
        css = css.replace("@STYLE_URI@", &uri);
    }
    Ok(css)
}

pub fn read_meta(name: &str) -> Result<Meta, String> {
    if name.is_empty() || name.starts_with('.') || name.contains('/') {
        return Err(format!("bad style name `{name}`"));
    }
    let dir = styles_dir().join(name);
    let mut meta = match std::fs::read_to_string(dir.join("meta.toml")) {
        Ok(text) => toml::from_str::<Meta>(&text)
            .map_err(|e| format!("style `{name}`: meta.toml: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Meta::default(),
        Err(e) => return Err(format!("style `{name}`: meta.toml: {e}")),
    };
    meta.sheets = meta.sheets.map(|p| resolve(&dir, &p));
    meta.wallpaper = meta.wallpaper.map(|p| resolve(&dir, &p));
    meta.chosen = std::fs::read_to_string(background_file(name)).ok().map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file());
    resolve_scene(&mut meta, &dir);
    drop_missing_slides(&mut meta);
    Ok(meta)
}

fn shape(meta: &Meta) -> String {
    format!("--radius: {}px; --bar-radius: {}px; {}", meta.radius, meta.bar_radius, features::miku::palette(meta))
}

fn load_vars(vars: &gtk::CssProvider, shape: &str, material: Option<&Path>) {
    let colors = material.map(material_vars).unwrap_or_default();
    vars.load_from_string(&format!("window {{ {shape}{colors} }}\n"));
}

/// `{"surface_container": "#221f1e", …}` → ` --m3-surface-container: #221f1e;…`.
fn material_vars(path: &Path) -> String {
    let map: std::collections::BTreeMap<String, String> = match std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(map) => map,
        Err(e) => {
            log::warn!("material colours {}: {e}", path.display());
            return String::new();
        }
    };
    map.iter()
        .filter(|(k, v)| k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && v.starts_with('#'))
        .map(|(k, v)| format!(" --m3-{}: {v};", k.replace('_', "-")))
        .collect()
}

fn resolve_scene(meta: &mut Meta, dir: &Path) {
    let Some(scene) = &mut meta.scene else { return };
    for slide in &mut scene.slides {
        slide.image = slide.image.take().map(|p| resolve(dir, &p));
        slide.video = slide.video.take().map(|p| resolve(dir, &p));
        // nan and inf are numbers to TOML.
        slide.from = if slide.from.is_finite() { slide.from.max(0.0) } else { 0.0 };
        slide.to = slide.to.filter(|to| to.is_finite());
        slide.apple_at = slide.apple_at.map(|part| if part.is_finite() { part.clamp(0.0, 1.0) } else { 0.5 });
        slide.apple_size = if slide.apple_size.is_finite() { slide.apple_size.clamp(0.25, 1.5) } else { 1.0 };
    }
    // A part with no length would give way to the next at once, round and round.
    scene.slides.retain(|slide| {
        let empty = slide.to.is_some_and(|to| to <= slide.from);
        if empty {
            log::warn!("scene: a slide from {} to {:?} is left out", slide.from, slide.to);
        }
        !empty
    });
}

/// Leaves out the slides whose clip or picture is not on disk, so that a style
/// shipped without its clip (shinigami's is made by clips/make.sh) shows its
/// wallpaper instead of a scene that cannot play.
fn drop_missing_slides(meta: &mut Meta) {
    let Some(scene) = &mut meta.scene else { return };
    let all = scene.slides.len();
    scene.slides.retain(|slide| [&slide.video, &slide.image].into_iter().flatten().all(|p| p.exists()));
    if scene.slides.len() < all {
        log::info!("scene: {} of {all} slides left out, their files are not there", all - scene.slides.len());
    }
}

/// The scene of the style `name`, read from its meta.toml alone (the scene's
/// own process does not load styles).
pub fn scene_of(name: &str) -> Result<Option<Scene>, String> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(format!("bad style name `{name}`"));
    }
    let dir = styles_dir().join(name);
    let text = std::fs::read_to_string(dir.join("meta.toml")).map_err(|e| format!("style `{name}`: meta.toml: {e}"))?;
    let mut meta = toml::from_str::<Meta>(&text).map_err(|e| format!("style `{name}`: meta.toml: {e}"))?;
    resolve_scene(&mut meta, &dir);
    drop_missing_slides(&mut meta);
    Ok(meta.scene)
}

pub fn styles_dir() -> PathBuf {
    std::env::var_os("YAMATO_STYLES")
        .map(PathBuf::from)
        .unwrap_or_else(|| util::config_dir().join("styles"))
}

fn state_file() -> PathBuf {
    util::state_dir().join("style")
}

fn background_file(name: &str) -> PathBuf {
    util::state_dir().join("wallpapers").join(name)
}

fn resolve(dir: &Path, path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~") {
        return glib::home_dir().join(rest);
    }
    dir.join(path)
}

/// Resolves each `@[English|Русский]@` in a style's file to the part in the
/// interface language: the second for Russian, the first otherwise. A piece that
/// is not such a pair stays as written.
fn localize(text: &str, russian: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("@[") {
        let (before, token) = rest.split_at(at);
        out.push_str(before);
        let pair = token[2..].find("]@").map(|end| (&token[2..2 + end], &token[end + 4..]));
        match pair.and_then(|(body, after)| Some((body.split_once('|')?, after))) {
            Some(((english, other), after)) if !english.contains('\n') && !other.contains('\n') => {
                out.push_str(if russian { other } else { english });
                rest = after;
            }
            _ => {
                out.push_str("@[");
                rest = &token[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Rewrites `current` from the style; files the style lacks become empty so
/// nothing of the previous style lingers.
fn export(dir: &Path, current: &Path) {
    let dir_str = dir.to_string_lossy();
    let russian = crate::i18n::lang() == "ru";
    for (src, dst) in EXPORTS {
        let text = std::fs::read_to_string(dir.join(src)).unwrap_or_default();
        let text = localize(&text.replace("@STYLE_DIR@", &dir_str), russian);
        if let Err(e) = util::write_atomic(&current.join(dst), text.as_bytes()) {
            log::warn!("export {dst}: {e}");
        }
    }
}

/// Recolours running kitty instances started with yamato's kitty config, which
/// listens on `$XDG_RUNTIME_DIR/yamato-kitty-<pid>`.
fn recolor_kitty(colors: &Path) {
    // A style without kitty colours sends kitty back to its own config.
    let reload = std::fs::metadata(colors).map_or(true, |m| m.len() == 0);
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(runtime) else {
        return;
    };
    let colors = colors.to_string_lossy();
    for entry in entries.filter_map(Result::ok) {
        if !entry.file_name().to_string_lossy().starts_with("yamato-kitty-") {
            continue;
        }
        let to = format!("unix:{}", entry.path().display());
        if reload {
            util::spawn_argv(&["kitten", "@", "--to", &to, "load-config"]);
        } else {
            util::spawn_argv(&["kitten", "@", "--to", &to, "set-colors", "--all", "--configured", &colors]);
        }
    }
}

/// The wallpaper picked in the wallpaper panel; `yamato-wallpaper` keeps it in
/// ii's config, as ii does.
pub(crate) fn user_wallpaper() -> Option<PathBuf> {
    ii_wallpaper().map(|(_, image)| image)
}

fn ii_wallpaper() -> Option<(PathBuf, PathBuf)> {
    let path = glib::user_config_dir().join("illogical-impulse/config.json");
    let config: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    let wallpaper = PathBuf::from(config["background"]["wallpaperPath"].as_str()?);
    wallpaper.is_file().then_some((path, wallpaper))
}

fn refresh_hz(display: &gdk::Display) -> u32 {
    let max_mhz = display
        .monitors()
        .iter::<gdk::Monitor>()
        .filter_map(Result::ok)
        .map(|m| m.refresh_rate())
        .max()
        .unwrap_or(60_000);
    ((max_mhz + 500) / 1000).clamp(30, 360) as u32
}

/// `awww img`; while awww-daemon is still starting (login) the call fails, so it is
/// retried for a few seconds unless a newer request came in.
fn set_wallpaper(path: &Path, transition: &str, secs: f32, fps: u32) {
    let request = WALLPAPER_REQUEST.with(Cell::get);
    let argv: Vec<String> = vec![
        "awww".into(),
        "img".into(),
        path.to_string_lossy().into_owned(),
        "--transition-type".into(),
        transition.into(),
        "--transition-duration".into(),
        format!("{secs}"),
        "--transition-fps".into(),
        fps.to_string(),
    ];
    run_awww(argv, request, 40);
}

/// At startup awww-daemon has put its last picture back by itself, and that may be
/// one the user chose over the style's: the style's own is set only when awww
/// shows none (a first run). Retried like `set_wallpaper` while the daemon starts.
fn restore_wallpaper(path: PathBuf, output: Option<glib::GString>, fps: u32, attempts: u32) {
    let request = WALLPAPER_REQUEST.with(Cell::get);
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let process = match gio::Subprocess::newv(&["awww".as_ref(), "query".as_ref()], flags) {
        Ok(p) => p,
        Err(e) => return log::warn!("wallpaper: {e}"),
    };
    process.clone().communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        if WALLPAPER_REQUEST.with(Cell::get) != request {
            return;
        }
        if process.is_successful() {
            let shown = result.ok().and_then(|(out, _)| out).unwrap_or_default();
            // awww-daemon runs with --no-cache, so it starts empty and the last
            // picture appears here, growing from the middle of the screen.
            if !shown.contains("image:") {
                let last = displayed_image(output.as_deref()).unwrap_or(path);
                set_wallpaper(&last, "grow", 1.6, fps);
            }
        } else if attempts > 0 {
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                if WALLPAPER_REQUEST.with(Cell::get) == request {
                    restore_wallpaper(path, output, fps, attempts - 1);
                }
            });
        }
    });
}

/// New awww versions use a leading flag byte and NUL-separated fields.
/// Older ones separate resize, filter and path by spaces. Keep spaces in names.
fn cached_image(bytes: &[u8]) -> Option<&Path> {
    use std::os::unix::ffi::OsStrExt;
    let path = if bytes.contains(&0) {
        let last = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        Path::new(std::ffi::OsStr::from_bytes(last.rsplit(|&c| c == 0).next()?))
    } else {
        Path::new(std::str::from_utf8(bytes).ok()?.trim_end_matches(['\r', '\n']).splitn(3, ' ').nth(2)?)
    };
    path.is_absolute().then_some(path)
}

pub(crate) fn displayed_image(output: Option<&str>) -> Option<PathBuf> {
    wallpaper_entry(output).map(|(_, image)| image)
}

/// The file to monitor and the path it describes. Without awww, a swaybg /
/// mpvpaper service shares one ii setting across all outputs.
pub(crate) fn wallpaper_entry(output: Option<&str>) -> Option<(PathBuf, PathBuf)> {
    if glib::find_program_in_path("awww").is_none() {
        return ii_wallpaper();
    }
    // Prefer the actual connector over a newer entry from a nested session.
    let root = glib::user_cache_dir().join("awww");
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .filter(|d| d.path().is_dir())
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter_map(|f| {
            let meta = f.metadata().ok()?;
            (meta.is_file() && meta.len() <= 8192).then_some((meta.modified().ok()?, f.path()))
        })
        .collect();
    entries.sort_by_key(|(mtime, file)| {
        let matched = output.is_some_and(|name| file.file_name().is_some_and(|f| f == name));
        std::cmp::Reverse((matched, *mtime))
    });
    entries.into_iter().find_map(|(_, file)| {
        let bytes = std::fs::read(&file).ok()?;
        let path = cached_image(&bytes)?;
        path.is_file().then(|| (file, path.to_owned()))
    })
}

fn run_awww(argv: Vec<String>, request: u64, attempts: u32) {
    if WALLPAPER_REQUEST.with(Cell::get) != request {
        return;
    }
    let args: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_ref()).collect();
    let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_PIPE;
    let process = match gio::Subprocess::newv(&args, flags) {
        Ok(p) => p,
        Err(e) => return log::warn!("wallpaper: {e}"),
    };
    WALLPAPER_JOB.with(|task| task.replace(Some(process.clone())));
    process.clone().communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        if WALLPAPER_REQUEST.with(Cell::get) != request { return; }
        WALLPAPER_JOB.with(RefCell::take);
        if process.has_exited() && process.is_successful() {
            return;
        }
        if attempts > 0 {
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                run_awww(argv, request, attempts - 1)
            });
        } else {
            let err = result.ok().and_then(|(_, e)| e).unwrap_or_default();
            log::warn!("wallpaper: awww failed: {}", err.trim());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_style_file_carries_its_text_in_both_languages() {
        let conf = "placeholder_text = @[password|пароль]@\nfail_text = <b>@[cold ($ATTEMPTS)|холодно ($ATTEMPTS)]@</b>\n";
        assert_eq!(localize(conf, false), "placeholder_text = password\nfail_text = <b>cold ($ATTEMPTS)</b>\n");
        assert_eq!(localize(conf, true), "placeholder_text = пароль\nfail_text = <b>холодно ($ATTEMPTS)</b>\n");
        // Only a closed pair on one line is a token.
        for plain in ["text = cmd[update:1000] date", "a @[b]@ c", "mail@[host", "@[one|\ntwo]@", ""] {
            assert_eq!(localize(plain, true), plain);
        }
        assert_eq!(localize("@[a|b]@@[c|d]@", false), "ac");
    }

    #[test]
    fn layout_is_selected_by_each_theme_without_writing_the_global_bar() {
        let meta = |data: &str| toml::from_str::<Meta>(data).unwrap().layout();
        assert_eq!(meta("ii_bar = true"), Layout::Ii);
        assert_eq!(meta("split = true"), Layout::Split);
        assert_eq!(meta("rail = true"), Layout::Rail);
        assert_eq!(meta(""), Layout::Bar);
    }

    #[test]
    fn an_explicit_wallpaper_pauses_the_live_scene_until_reselected() {
        let mut theme = Meta { sheets: Some("sheets".into()), ..Meta::default() };
        assert!(theme.live());
        theme.chosen = Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("styles/miku/pulse.svg"));
        assert!(!theme.live());
        assert_eq!(theme.background(), theme.chosen);
        theme.chosen = None;
        assert!(theme.live());
    }

    #[test]
    fn awww_cache_formats() {
        let expected = Some(Path::new("/img/Last Train.png"));
        assert_eq!(cached_image(b"\0crop:center\0Lanczos3\0/img/Last Train.png"), expected);
        assert_eq!(cached_image(b"crop Lanczos3 /img/Last Train.png\n"), expected);
        assert_eq!(cached_image(b"\0crop:center\0Lanczos3\0"), None);
        assert_eq!(cached_image(b"color 000000"), None);
    }

    #[test]
    fn scene_leaves_out_slides_with_no_length() {
        let mut meta: Meta = toml::from_str(
            r#"
            [[scene.slides]]
            video = "a.mp4"
            from = nan
            to = 4.0
            [[scene.slides]]
            video = "a.mp4"
            from = 4.0
            to = 4.0
            [[scene.slides]]
            video = "a.mp4"
            from = -2.0
            to = inf
            "#,
        )
        .unwrap();
        resolve_scene(&mut meta, Path::new("/styles/x"));
        let slides = meta.scene.unwrap().slides;
        assert_eq!(slides.len(), 2);
        assert_eq!((slides[0].from, slides[0].to), (0.0, Some(4.0)));
        assert_eq!((slides[1].from, slides[1].to), (0.0, None));
        assert_eq!(slides[0].video.as_deref(), Some(Path::new("/styles/x/a.mp4")));
    }
}
