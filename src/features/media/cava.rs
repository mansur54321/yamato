//! The players, reactive wallpaper and their live previews share one CAVA
//! stream. Each surface interpolates the spectrum on its own frame clock.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

use super::frequency::Wall;

pub(super) const BANDS: usize = 256;
const BARS: usize = 40;
const GAP: f32 = 3.0;
const CONFIG: &str = "\
[general]
framerate = 100
bars = {bands}
sleep_timer = 0
[input]
method = pulse
source = auto
[output]
method = raw
raw_target = /dev/stdout
data_format = binary
bit_format = 8bit
channels = mono
mono_option = average
[smoothing]
noise_reduction = 18
";

#[derive(Default)]
struct Feed {
    views: RefCell<Vec<Weak<Cava>>>,
    process: RefCell<Option<gio::Subprocess>>,
    serial: Cell<u64>,
    last: RefCell<Option<[u8; BANDS]>>,
    pending: Cell<usize>,
}

thread_local! {
    static AUDIO: Rc<Feed> = Rc::default();
}

// Wallpaper surfaces are replaced asynchronously. Keep an existing FFT
// running until the replacement maps or its request is cancelled. Each
// output releases its own hold, even on a decode failure.
pub(super) struct Handoff(Rc<Feed>);

pub(super) fn handoff() -> Option<Handoff> {
    AUDIO.with(|feed| {
        feed.process.borrow().as_ref()?;
        feed.pending.set(feed.pending.get() + 1);
        Some(Handoff(feed.clone()))
    })
}

impl Drop for Handoff {
    fn drop(&mut self) {
        self.0.pending.set(self.0.pending.get() - 1);
        self.0.sync();
    }
}

mod imp {
    use super::*;
    use gtk::{gdk, graphene, gsk};

    pub struct Spectrum {
        pub heights: Cell<[f32; BANDS]>,
        pub playhead: Cell<Option<f32>>,
        pub(super) wall: OnceCell<Wall>,
    }

    impl Default for Spectrum {
        fn default() -> Self {
            Self { heights: Cell::new([0.; BANDS]), playhead: Cell::new(None), wall: OnceCell::new() }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Spectrum {
        const NAME: &'static str = "YamatoSpectrum";
        type Type = super::Spectrum;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Spectrum {}

    impl WidgetImpl for Spectrum {
        fn realize(&self) {
            self.parent_realize();
            if let Some(wall) = self.wall.get() {
                let renderer = self.obj().native().and_then(|n| n.renderer());
                wall.realize(renderer.as_ref());
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let width = widget.width() as f32;
            let h = widget.height() as f32;
            if width < 1. || h < 1. {
                return;
            }
            let heights = self.heights.get();
            if let Some(wall) = self.wall.get() {
                // An opening card already has the still poster. Keep the
                // analyser in phase, but wait for the live surface before
                // drawing hundreds of scaled layers into a temporary frame.
                if let Some(panel) = widget.ancestor(crate::widgets::RevealBin::static_type())
                    .and_downcast::<crate::widgets::RevealBin>()
                    && panel.progress() != 1.
                {
                    return;
                }
                wall.snapshot(snapshot, (width, h), &heights);
                return;
            }
            let ink = widget.color();
            let playhead = self.playhead.get();
            let wave = playhead.is_some();
            let small = widget.has_css_class("mi-eq");
            let n = if small { 5 } else if widget.has_css_class("mixer-spectrum") { 23 }
                else if wave { (width / 5.2).round().clamp(24., 96.) as usize } else { BARS };
            let gap = if small { 1.75 } else if wave { 2. } else { GAP };
            let step = (width + gap) / n as f32;
            let bar = (step - gap).max(1.);
            let round = !crate::widgets::square_corners();
            let glass = crate::anim::motion().glass;
            for i in 0..n {
                let level = heights[bins(i, n)].iter().copied().fold(0., f32::max);
                let k = (level / h).clamp(0., 1.);
                let height = if wave || small { h * k.sqrt() } else { level }.max(1.5).min(h);
                let x = i as f32 * step;
                let rect = graphene::Rect::new(x, if wave || small { (h - height) / 2. } else { h - height }, bar, height);
                let t = if glass { (i as f32 / n as f32).powi(3) * 0.56 + k * 0.2 } else { 0. };
                let mix = |c: f32, to: f32| c + (to - c) * t;
                let color = gdk::RGBA::new(
                    mix(ink.red(), 1.),
                    mix(ink.green(), 0.49),
                    mix(ink.blue(), 0.71),
                    ink.alpha() * (0.62 + 0.38 * k.sqrt())
                        * if playhead.is_some_and(|p| x + bar * 0.5 > width * p) { 0.69 } else { 1. },
                );
                let rounded = round && height > 3.;
                if rounded {
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, (bar * 0.46).min(2.5)));
                }
                snapshot.append_color(&color, &rect);
                if rounded {
                    snapshot.pop();
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct Spectrum(ObjectSubclass<imp::Spectrum>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn bar_count(widget: &Spectrum, width: f32) -> usize {
    if widget.has_css_class("mi-eq") {
        5
    } else if widget.has_css_class("mixer-spectrum") {
        23
    } else if widget.imp().playhead.get().is_some() {
        (width / 5.2).round().clamp(24., 96.) as usize
    } else {
        BARS
    }
}

/// Interpolate at the output rate. A band travelling less than half a
/// physical pixel has not changed its rendered geometry yet.
fn quantize(levels: &[f64; BANDS], height: i32, scale: i32) -> [f32; BANDS] {
    let steps = (2 * scale.max(1)) as f64;
    levels.map(|v| ((v * f64::from(height) * steps / 255.).round() / steps) as f32)
}

/// Quantize *after* peak-pooling to the widget's actual rendered bar count so
/// small equalizers (e.g. Miku's 5-bar `.mi-eq`) never repaint on invisible sub-bin jitter.
fn quantize_bars(levels: &[f64; BANDS], count: usize, height: i32, scale: i32, wave_or_small: bool) -> Vec<f32> {
    let h = f64::from(height.max(1));
    let steps = (2 * scale.max(1)) as f64;
    (0..count)
        .map(|i| {
            let peak = levels[bins(i, count)].iter().copied().fold(0.0_f64, f64::max);
            let k = (peak / 255.).clamp(0., 1.);
            let px = if wave_or_small { h * k.sqrt() } else { h * k };
            ((px * steps).round() / steps) as f32
        })
        .collect()
}

pub struct Cava {
    area: Spectrum,
    levels: RefCell<[f64; BANDS]>,
    last_bars: RefCell<Vec<f32>>,
    target_bins: Cell<[u8; BANDS]>,
    running: Cell<bool>,
    covered: Cell<bool>,
    wallpaper_interval: Cell<i64>,
    last_step: Cell<i64>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Cava {
    pub(super) fn seek_track(&self, seek: &super::seek::SeekBar) -> gtk::Overlay {
        self.area.set_can_target(false);
        self.area.set_margin_start(5);
        self.area.set_margin_end(5);
        let track = gtk::Overlay::builder().hexpand(true).child(&self.area).build();
        seek.attach_spectrum(&self.area);
        track.add_overlay(seek);
        track
    }

    pub fn new() -> Rc<Self> {
        Self::build(None)
    }

    pub(super) fn wallpaper(wall: Wall) -> Rc<Self> {
        Self::build(Some(wall))
    }

    fn build(wall: Option<Wall>) -> Rc<Self> {
        let area: Spectrum = glib::Object::new();
        if let Some(wall) = wall {
            area.imp().wall.get_or_init(|| wall);
        } else {
            area.add_css_class("media-cava");
        }
        area.set_hexpand(true);
        area.set_visible(glib::find_program_in_path("cava").is_some());
        let view = Rc::new(Cava {
            area,
            levels: RefCell::new([0.; BANDS]),
            last_bars: RefCell::default(),
            target_bins: Cell::new([0; BANDS]),
            running: Cell::new(false),
            covered: Cell::new(false),
            wallpaper_interval: Cell::new(0),
            last_step: Cell::new(0),
            tick: RefCell::default(),
            timer: RefCell::default(),
        });
        AUDIO.with(|feed| {
            let mut views = feed.views.borrow_mut();
            views.retain(|w| w.strong_count() > 0);
            views.push(Rc::downgrade(&view));
        });
        let weak = Rc::downgrade(&view);
        view.area.connect_map(move |area| AUDIO.with(|feed| {
            let Some(view) = weak.upgrade() else { return };
            if let Some(wall) = area.imp().wall.get() {
                let views = feed.views.borrow();
                for other in views.iter().filter_map(Weak::upgrade) {
                    if !Rc::ptr_eq(&other, &view) && other.active() && !other.covered.get()
                        && let Some(active) = other.area.imp().wall.get()
                    {
                        wall.match_phase(active);
                        *view.levels.borrow_mut() = *other.levels.borrow();
                        break;
                    }
                }
                view.animate();
            }
            feed.sync();
            if view.active() && let Some(frame) = *feed.last.borrow() {
                view.sample(frame);
            }
        }));
        let weak = Rc::downgrade(&view);
        view.area.connect_unmap(move |_| {
            if let Some(view) = weak.upgrade() {
                view.clear(false);
            }
            AUDIO.with(Feed::sync);
        });
        let weak = Rc::downgrade(&view);
        crate::anim::watch_enabled(&view.area, move |enabled| {
            let Some(view) = weak.upgrade().filter(|v| v.area.is_mapped()) else { return };
            if !enabled {
                view.clear(false);
                view.area.queue_draw();
            } else if view.area.imp().wall.get().is_some() {
                view.animate();
            }
            AUDIO.with(Feed::sync);
        });
        view
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.area.upcast_ref()
    }

    pub fn observe_desktop(self: &Rc<Self>, shell: &crate::app::Shell) {
        let (weak, s) = (Rc::downgrade(self), shell.clone());
        let sync = move || {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Some(window) = view
                .area
                .root()
                .and_downcast::<gtk::Window>()
                .filter(|w| w.is_mapped() && (w.has_css_class("yamato-desktop") || w.has_css_class("yamato-frequency")))
            else {
                return glib::ControlFlow::Continue;
            };
            let Some(monitor) = window.monitor() else { return glib::ControlFlow::Continue };
            let output = monitor.connector();
            let state = s.niri().state();
            let ws = state
                .workspaces
                .workspaces
                .values()
                .find(|ws| ws.is_active && ws.output.as_deref() == output.as_deref());
            let geo = monitor.geometry();
            let (width, height) = (window.width(), window.height());
            let hypr = s.niri().backend() == crate::niri::Backend::Hyprland;
            let left = window.margin(Edge::Left) + if hypr { geo.x() } else { 0 };
            let local_top = if window.is_anchor(Edge::Top) {
                window.margin(Edge::Top)
            } else {
                (geo.height() - height) / 2
            };
            let top = local_top + if hypr { geo.y() } else { 0 };
            if width <= 0 || height <= 0 { return glib::ControlFlow::Continue; }
            let rect = (left, top, width, height);
            let mut tiles = state.windows.windows.values().filter_map(|w| {
                if w.is_floating || !ws.is_some_and(|ws| w.workspace_id == Some(ws.id)) {
                    return None;
                }
                let (x, y) = w.layout.tile_pos_in_workspace_view?;
                let (ox, oy) = w.layout.window_offset_in_tile;
                let (ww, wh) = w.layout.window_size;
                Some((x + ox, y + oy, ww, wh))
            });
            let (covered, interval_changed) = if window.has_css_class("yamato-frequency") {
                let (hidden, interval) = wallpaper_visibility(rect, tiles, monitor.refresh_rate());
                let changed = view.wallpaper_interval.replace(interval) != interval;
                (hidden, changed)
            } else {
                (tiles.any(|tile| contains(tile, rect)), false)
            };
            if view.covered.replace(covered) != covered {
                log::debug!("media: desktop spectrum covered={covered}");
                if covered {
                    view.stop_driver();
                } else {
                    view.clear(true);
                    if view.area.imp().wall.get().is_some() { view.animate(); }
                    if view.active()
                        && let Some(latest) = AUDIO.with(|f| *f.last.borrow())
                    {
                        view.sample(latest);
                    }
                }
                AUDIO.with(Feed::sync);
            } else if interval_changed && !covered && view.area.imp().wall.get().is_some() {
                view.stop_driver();
                view.animate();
            }
            glib::ControlFlow::Continue
        };
        let first = sync.clone();
        self.area.connect_map(move |_| {
            let once = first.clone();
            glib::idle_add_local_once(move || {
                once();
            });
        });
        shell.niri().subscribe(move |changed| {
            if changed.windows || changed.workspaces || changed.layout { sync() } else { glib::ControlFlow::Continue }
        });
    }

    pub fn set_running(&self, on: bool) {
        if self.area.has_css_class("mixer-spectrum") {
            self.area.set_opacity(if on { 1. } else { 0. });
        }
        if self.running.replace(on) && !on {
            self.clear(true);
        }
        AUDIO.with(Feed::sync);
    }

    fn active(&self) -> bool {
        self.running.get()
            && !self.covered.get()
            && self.area.is_mapped()
            && self.area.is_visible()
            && crate::anim::motion().enabled
    }

    fn stop_driver(&self) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }

    fn clear(&self, redraw: bool) {
        let visible = redraw && self.area.is_mapped();
        let is_wall = self.area.imp().wall.get().is_some();
        if !(visible && is_wall) {
            self.stop_driver();
        }
        self.target_bins.set([0; BANDS]);
        self.levels.borrow_mut().fill(0.);
        self.last_bars.borrow_mut().clear();
        if let Some(wall) = self.area.imp().wall.get() { wall.quiet(); }
        self.area.imp().heights.set([0.; BANDS]);
        if visible { self.area.queue_draw(); }
    }

    fn sample(self: &Rc<Self>, frame: [u8; BANDS]) {
        if self.covered.get() {
            return;
        }
        if self.target_bins.replace(frame) != frame {
            self.animate();
        }
    }

    fn step(&self, now: i64) -> glib::ControlFlow {
        let prev = self.last_step.replace(now);
        let dt = (now - prev).clamp(0, 100_000) as f64 / 1e6;
        let wall = self.area.imp().wall.get();
        if wall.is_some() && !self.running.get() {
            self.area.queue_draw();
            return glib::ControlFlow::Continue;
        }
        let settled = smooth(&mut self.levels.borrow_mut(), &self.target_bins.get(), dt);
        if let Some(wall) = wall {
            wall.advance(&self.levels.borrow(), dt as f32);
            self.area.imp().heights.set(self.levels.borrow().map(|v| v as f32));
            self.area.queue_draw();
        } else {
            let count = bar_count(&self.area, self.area.width() as f32);
            let wave_or_small = self.area.imp().playhead.get().is_some() || self.area.has_css_class("mi-eq");
            let bars = quantize_bars(&self.levels.borrow(), count, self.area.height(), self.area.scale_factor(), wave_or_small);
            if *self.last_bars.borrow() != bars {
                *self.last_bars.borrow_mut() = bars;
                let heights = quantize(&self.levels.borrow(), self.area.height(), self.area.scale_factor());
                self.area.imp().heights.set(heights);
                self.area.queue_draw();
            }
        }
        if settled && wall.is_none() {
            self.tick.take();
            self.timer.take();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    }

    fn animate(self: &Rc<Self>) {
        if self.covered.get() || !crate::anim::motion().enabled { return; }
        let interval = self.wallpaper_interval.get();
        if interval > 0 && self.area.imp().wall.get().is_some() {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            if self.timer.borrow().is_some() {
                return;
            }
            self.last_step.set(glib::monotonic_time());
            let weak = Rc::downgrade(self);
            let id = glib::timeout_add_local(Duration::from_micros(interval as u64), move || {
                let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
                if view.covered.get() || !view.area.is_mapped() {
                    view.timer.take();
                    return glib::ControlFlow::Break;
                }
                view.step(glib::monotonic_time())
            });
            self.timer.replace(Some(id));
            return;
        }
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        if self.tick.borrow().is_some() {
            return;
        }
        self.last_step.set(glib::monotonic_time());
        let weak = Rc::downgrade(self);
        let id = self.area.add_tick_callback(move |_, _| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            view.step(glib::monotonic_time())
        });
        self.tick.replace(Some(id));
    }
}

impl Feed {
    fn sync(self: &Rc<Self>) {
        let wanted = self.views.borrow().iter().filter_map(Weak::upgrade).any(|v| v.active());
        if (!wanted && self.pending.get() != 0) || wanted == self.process.borrow().is_some() {
            return;
        }
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        if !wanted {
            self.last.take();
            if let Some(p) = self.process.take() {
                p.force_exit();
            }
            return;
        }
        let process = match spawn() {
            Ok(process) => process,
            Err(e) => return log::warn!("media: cava: {e}"),
        };
        let Some(out) = process.stdout_pipe() else {
            process.force_exit();
            return;
        };
        self.process.replace(Some(process));
        let feed = self.clone();
        glib::spawn_future_local(async move {
            let mut frame = [0u8; BANDS];
            while let Ok((buffer, BANDS, None)) = out.read_all_future(frame, glib::Priority::DEFAULT).await {
                if feed.serial.get() != serial {
                    return;
                }
                frame = buffer;
                let prev = feed.last.replace(Some(frame));
                if prev == Some(frame) && frame.iter().all(|&b| b == 0) {
                    continue;
                }
                let mut seen = false;
                for view in feed.views.borrow().iter().filter_map(Weak::upgrade).filter(|v| v.active()) {
                    view.sample(frame);
                    seen = true;
                }
                if !seen && feed.pending.get() == 0 {
                    feed.sync();
                    return;
                }
            }
            if feed.serial.get() == serial {
                let was_streaming = feed.last.take().is_some();
                feed.process.take();
                for view in feed.views.borrow().iter().filter_map(Weak::upgrade) {
                    view.clear(true);
                }
                // A disappearing output can end CAVA mid-track, without any
                // MPRIS status change. Retry a working feed, never a bad config.
                if was_streaming {
                    glib::timeout_future(std::time::Duration::from_millis(650)).await;
                    if feed.serial.get() == serial {
                        feed.sync();
                    }
                }
            }
        });
    }
}

fn config_path() -> PathBuf {
    glib::user_runtime_dir().join("yamato-cava.conf")
}

/// Tile geometry includes the compositor's gaps. Keep a moving background
/// behind translucent terminals, but avoid full-rate redraws of just the
/// margins. Floating panels and desktop controls are excluded by the caller.
fn wallpaper_visibility(
    (x, y, w, h): (i32, i32, i32, i32),
    tiles: impl Iterator<Item = (f64, f64, i32, i32)>,
    millihertz: i32,
) -> (bool, i64) {
    use gtk::cairo::{RectangleInt, Region};
    let visible = Region::create_rectangle(&RectangleInt::new(x, y, w, h));
    for (left, top, width, height) in tiles {
        if width < 1 || height < 1 { continue; }
        let tile = RectangleInt::new(left.round() as i32, top.round() as i32, width, height);
        if visible.subtract_rectangle(&tile).is_err() { return (false, 0); }
    }
    let area: i64 = (0..visible.num_rectangles()).map(|i| {
        let r = visible.rectangle(i);
        i64::from(r.width()) * i64::from(r.height())
    }).sum();
    if area == 0 { return (true, 0); }
    // Aim near 48 fps at an integer divisor of the display refresh.
    let stride = (i64::from(millihertz) + 24_000) / 48_000;
    let interval = if stride > 1 && 10 * area <= i64::from(w) * i64::from(h) {
        stride * 1_000_000_000 / i64::from(millihertz)
    } else {
        0
    };
    (false, interval)
}

#[test]
fn overlapping_tiles_count_once_and_an_open_desktop_runs_at_native_refresh() {
    let screen = (0, 0, 2560, 1080);
    let left = (13., 65., 1261, 1002);
    let right = (1286., 65., 1261, 1002);
    for (tiles, result) in [
        (vec![], (false, 0)),
        (vec![left, left], (false, 0)),
        (vec![left, right], (false, 20_000)),
        (vec![(0., 0., 2560, 1080)], (true, 0)),
        (vec![(-2560., 0., 2560, 1080)], (false, 0)),
    ] {
        assert_eq!(wallpaper_visibility(screen, tiles.into_iter(), 200_000), result);
    }
    assert_eq!(wallpaper_visibility(screen, [left,right].into_iter(), 60_000), (false, 0));
    assert_eq!(wallpaper_visibility(screen, [left,right].into_iter(), 0), (false, 0));
}

fn contains((x, y, w, h): (f64, f64, i32, i32), (left, top, width, height): (i32, i32, i32, i32)) -> bool {
    x <= f64::from(left)
        && y <= f64::from(top)
        && x + f64::from(w) >= f64::from(left + width)
        && y + f64::from(h) >= f64::from(top + height)
}

#[test]
fn only_a_fully_covered_card_can_skip_redraws() {
    let card = (386, 362, 450, 356);
    assert!(contains((13., 65., 1261, 1002), card));
    assert!(!contains((13., 65., 800, 1002), card));
    assert!(!contains((1280., 65., 1261, 1002), card));
    assert!(contains((-2560., 0., 2560, 1080), (-2160, 360, 440, 350)));
}

fn spawn() -> Result<gio::Subprocess, glib::Error> {
    let path = config_path();
    std::fs::write(&path, CONFIG.replace("{bands}", &BANDS.to_string()))
        .map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()))?;
    gio::Subprocess::newv(
        &["cava".as_ref(), "-p".as_ref(), path.as_os_str()],
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
}

/// Keep the entire frequency range, including a narrow peak at either end.
pub(super) fn bins(index: usize, count: usize) -> std::ops::Range<usize> {
    index * BANDS / count..(index + 1) * BANDS / count
}

/// A small text version for the lock screen, from the same stream. Reading
/// this never starts an analyser or exposes the track title.
pub fn spectrum() -> String {
    const HEIGHTS: &[char] = &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    AUDIO.with(|feed| {
        feed.last.borrow().as_ref().map_or_else(String::new, |frame| {
            (0..20).map(|i| HEIGHTS[usize::from(*frame[bins(i, 20)].iter().max().unwrap()) / 32]).collect()
        })
    })
}

fn smooth(levels: &mut [f64; BANDS], frame: &[u8; BANDS], dt: f64) -> bool {
    let attack = (-dt / 0.011).exp();
    let release = (-dt / 0.09).exp();
    let mut settled = true;
    for (v, &raw) in levels.iter_mut().zip(frame) {
        let target = f64::from(raw);
        let diff = (*v - target) * if target > *v { attack } else { release };
        *v = if diff.abs() < 0.5 {
            target
        } else {
            settled = false;
            target + diff
        };
    }
    settled
}

#[test]
fn same_spectrum_decay_at_different_refresh_rates() {
    let decay = |hz| {
        let mut levels = [200.0; BANDS];
        for _ in 0..hz / 10 {
            smooth(&mut levels, &[0; BANDS], 1.0 / f64::from(hz));
        }
        levels[0]
    };
    assert!((decay(60) - decay(200)).abs() < 1e-8);
    assert!(smooth(&mut [0.0; BANDS], &[0; BANDS], 0.005));
}

#[test]
fn unchanged_subpixel_spectrum_does_not_invalidate_the_desktop() {
    assert_eq!(quantize(&[0.5; BANDS], 25, 1), [0.; BANDS]);
    assert_eq!(quantize(&[255.; BANDS], 25, 1), [25.; BANDS]);
    assert_eq!(quantize(&[5.; BANDS], 25, 1), [0.5; BANDS]);
}

#[test]
fn peak_pooling_does_not_drop_the_top_or_bottom_octave() {
    for count in 1..=BANDS {
        assert!((0..count).flat_map(|i| bins(i, count)).eq(0..BANDS));
    }
}
