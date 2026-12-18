//! Winter dressing for styles that ask for it in meta.toml: `garland = true`
//! hangs a string of warm bulbs under the bar, `snow = true` lets a light snow
//! fall over the wallpaper. Both live on the Bottom layer, above the wallpaper
//! and under every window, take no input and no room: they only show where the
//! desktop does. The garland twinkles at 12 frames a second, the snow falls at
//! 30. Their timers keep only weak references so changing styles stops them.
//! `bokeh = true` adds big soft out-of-focus lights in front of the wallpaper
//! that drift with the pointer, the near ones further, as if seen in depth.
//! `yamato msg winter [on|off|toggle]` switches all of them for the session.

use std::cell::{Cell, OnceCell, RefCell};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, gio, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::app::Shell;

/// Height of the garland's strip under the bar, px: the wire sags in it and the
/// bulbs hang from the wire.
const GARLAND_HEIGHT: i32 = 20;
/// Distance between the points the wire hangs from, px.
const SPAN: f32 = 150.0;
/// Bulbs on one span of wire.
const BULBS_PER_SPAN: usize = 6;
/// Warm bulbs: amber, cranberry, pine, honey, rose, a cold one for contrast.
const BULB_COLORS: [(f32, f32, f32); 6] = [
    (1.0, 0.72, 0.30),
    (0.93, 0.33, 0.30),
    (0.45, 0.80, 0.45),
    (1.0, 0.86, 0.50),
    (0.98, 0.55, 0.60),
    (0.55, 0.75, 1.0),
];
/// Flakes per million square px.
const SNOW_DENSITY: f32 = 55.0;

// ---- shared ---------------------------------------------------------------------

/// A tiny deterministic generator: each bulb and flake keeps its look.
pub(super) struct Rng(pub u64);

impl Rng {
    pub(super) fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

pub(super) fn layer_window(
    app: &gtk::Application,
    monitor: &gdk::Monitor,
    name: &str,
    child: &impl IsA<gtk::Widget>,
) -> gtk::Window {
    let window = gtk::Window::builder().application(app).css_classes(["yamato-winter"]).child(child).build();
    window.init_layer_shell();
    window.set_namespace(Some(name));
    window.set_layer(Layer::Bottom);
    window.set_monitor(Some(monitor));
    window.set_keyboard_mode(KeyboardMode::None);
    window.connect_realize(|w| {
        if let Some(surface) = w.surface() {
            surface.set_input_region(Some(&gtk::cairo::Region::create()));
        }
    });
    window
}

/// Zero-IPC check: true when a true fullscreen window covers `monitor` on its
/// active workspace (leaves translucent tiled windows untouched).
pub(super) fn is_fullscreen_covered(niri: &crate::niri::Niri, monitor: &gdk::Monitor) -> bool {
    let Some(output) = monitor.connector() else { return false };
    let geo = monitor.geometry();
    let state = niri.state();
    let Some(ws) = state
        .workspaces
        .workspaces
        .values()
        .find(|w| w.is_active && w.output.as_deref() == Some(output.as_str()))
    else {
        return false;
    };
    state
        .windows
        .windows
        .values()
        .filter(|w| w.workspace_id == Some(ws.id))
        .any(|w| w.layout.window_size.0 >= geo.width() && w.layout.window_size.1 >= geo.height())
}

/// Redraws `widget` `fps` times a second; `step` gets the seconds since the last
/// frame. A timer, not a tick callback: the frame clock ticks at the monitor's
/// rate (200 Hz here) and every tick wakes the shell. A widget the compositor
/// does not show is not drawn, so a hidden one costs only the timer.
fn animate<W: IsA<gtk::Widget>>(
    widget: &W,
    fps: u32,
    paused: Option<Rc<Cell<bool>>>,
    step: impl Fn(&W, f32) + 'static,
) {
    let last = Cell::new(Instant::now());
    let weak = widget.downgrade();
    glib::timeout_add_local(Duration::from_secs_f64(1.0 / f64::from(fps)), move || {
        let Some(widget) = weak.upgrade() else { return glib::ControlFlow::Break };
        let now = Instant::now();
        let hidden = paused.as_ref().is_some_and(|p| p.get());
        if widget.is_mapped() && !hidden && crate::anim::motion().enabled {
            // After a pause the world does not jump ahead.
            step(&widget, now.duration_since(last.replace(now)).as_secs_f32().min(0.1));
            widget.queue_draw();
        } else {
            last.set(now);
        }
        glib::ControlFlow::Continue
    });
}

// ---- garland --------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Bulb {
    x: f32,
    y: f32,
    r: f32,
    g: f32,
    b: f32,
    speed: f32,
    phase: f32,
}

mod garland_imp {
    use super::*;

    #[derive(Default)]
    pub struct Garland {
        pub time: Cell<f32>,
        /// Cached static wire + bulb caps RenderNode and precomputed bulb descriptors for `(w, h)`.
        pub cache: RefCell<Option<(i32, i32, gsk::RenderNode, Vec<Bulb>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Garland {
        const NAME: &'static str = "YamatoGarland";
        type Type = super::Garland;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Garland {}

    impl WidgetImpl for Garland {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (wi, hi) = (obj.width(), obj.height());
            if wi <= 0 || hi <= 0 {
                return;
            }
            let mut cache = self.cache.borrow_mut();
            let rebuild = cache.as_ref().is_none_or(|(cw, ch, _, _)| *cw != wi || *ch != hi);
            if rebuild {
                let (w, h) = (wi as f32, hi as f32);
                let wire = gdk::RGBA::new(0.16, 0.12, 0.10, 0.85);
                let cap = gdk::RGBA::new(0.20, 0.16, 0.13, 1.0);
                let spans = (w / SPAN).ceil() as usize;
                let span = w / spans as f32;
                let sag = h * 0.42;
                let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
                let static_snap = gtk::Snapshot::new();
                let mut bulbs = Vec::with_capacity(spans * BULBS_PER_SPAN);
                for s in 0..spans {
                    let x0 = s as f32 * span;
                    let steps = 24;
                    for i in 0..steps {
                        let u = i as f32 / steps as f32;
                        let x = x0 + u * span;
                        let y = 1.5 + sag * 4.0 * u * (1.0 - u);
                        static_snap.append_color(&wire, &graphene::Rect::new(x, y, span / steps as f32 + 0.5, 1.2));
                    }
                    for b in 0..BULBS_PER_SPAN {
                        let u = (b as f32 + 0.5) / BULBS_PER_SPAN as f32;
                        let x = x0 + u * span;
                        let y = 1.5 + sag * 4.0 * u * (1.0 - u) + 1.0;
                        let (r, g, bl) = BULB_COLORS[(s * BULBS_PER_SPAN + b) % BULB_COLORS.len()];
                        let speed = 0.25 + rng.next() * 0.35;
                        let phase = rng.next() * TAU;
                        static_snap.append_color(&cap, &graphene::Rect::new(x - 1.5, y, 3.0, 2.0));
                        bulbs.push(Bulb { x, y, r, g, b: bl, speed, phase });
                    }
                }
                if let Some(node) = static_snap.to_node() {
                    *cache = Some((wi, hi, node, bulbs));
                }
            }
            let Some((_, _, static_node, bulbs)) = cache.as_ref() else { return };
            snapshot.append_node(static_node);
            let t = self.time.get();
            for b in bulbs {
                let glow = 0.62 + 0.38 * (0.5 + 0.5 * (t * b.speed * TAU + b.phase).sin());
                let halo = 7.0 + 2.0 * glow;
                let center = graphene::Point::new(b.x, b.y + 5.0);
                let stops = [
                    gsk::ColorStop::new(0.0, gdk::RGBA::new(b.r, b.g, b.b, 0.42 * glow)),
                    gsk::ColorStop::new(1.0, gdk::RGBA::new(b.r, b.g, b.b, 0.0)),
                ];
                let area = graphene::Rect::new(b.x - halo, b.y + 5.0 - halo, 2.0 * halo, 2.0 * halo);
                snapshot.append_radial_gradient(&area, &center, halo, halo, 0.0, 1.0, &stops);
                let bulb = graphene::Rect::new(b.x - 2.5, b.y + 1.5, 5.0, 7.0);
                let lit = 0.55 + 0.45 * glow;
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bulb, 2.5));
                snapshot.append_color(&gdk::RGBA::new(b.r * lit, b.g * lit, b.b * lit, 1.0), &bulb);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct Garland(ObjectSubclass<garland_imp::Garland>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Garland {
    fn new() -> Self {
        glib::Object::new()
    }
}

// ---- snow -----------------------------------------------------------------------

const FLAKE_BUCKETS: [f64; 4] = [0.42, 0.55, 0.68, 0.80];

/// Shared 16×16 antialiased snow-tinted disc texture so Snow renders all flakes
/// as batched quads with 0 RoundedClipNodes.
fn flake_texture() -> gdk::Texture {
    thread_local! {
        static TEX: OnceCell<gdk::Texture> = const { OnceCell::new() };
    }
    TEX.with(|cell| {
        cell.get_or_init(|| {
            const N: usize = 16;
            let mut px = vec![0u8; N * N * 4];
            let c = (N as f32 - 1.0) * 0.5;
            let r = N as f32 * 0.5 - 1.0;
            for y in 0..N {
                for x in 0..N {
                    let d = ((x as f32 - c).hypot(y as f32 - c) - r).clamp(-1.0, 1.0);
                    let a = (0.5 - 0.5 * d).clamp(0.0, 1.0);
                    let i = (y * N + x) * 4;
                    px[i] = (0.96 * 255.0 * a).round() as u8;
                    px[i + 1] = (0.97 * 255.0 * a).round() as u8;
                    px[i + 2] = (255.0 * a).round() as u8;
                    px[i + 3] = (255.0 * a).round() as u8;
                }
            }
            gdk::MemoryTexture::new(
                N as i32,
                N as i32,
                gdk::MemoryFormat::R8g8b8a8Premultiplied,
                &glib::Bytes::from_owned(px),
                N * 4,
            )
            .upcast()
        })
        .clone()
    })
}

#[derive(Clone, Copy)]
pub struct Flake {
    x: f32,
    y: f32,
    size: f32,
    speed: f32,
    bucket: u8,
    sway: f32,
    phase: f32,
}

/// One out-of-focus light: where it sits (fractions of the screen), how big
/// (fraction of the screen's width), how near (0 far … 1 near) and how bright.
#[derive(Clone, Copy)]
pub struct Light {
    x: f32,
    y: f32,
    radius: f32,
    depth: f32,
    alpha: f32,
    warmth: f32,
}

/// Lights at the lower edges, like the candle-lit room's own: a few near and big,
/// more far and small; none over the middle of the screen.
const LIGHTS: [Light; 16] = {
    const fn l(x: f32, y: f32, radius: f32, depth: f32, alpha: f32, warmth: f32) -> Light {
        Light { x, y, radius, depth, alpha, warmth }
    }
    [
        l(0.01, 0.62, 0.030, 0.85, 0.55, 1.0),
        l(0.07, 0.80, 0.046, 1.00, 0.50, 0.8),
        l(0.15, 0.95, 0.034, 0.75, 0.45, 1.0),
        l(0.04, 0.42, 0.014, 0.05, 0.35, 0.6),
        l(0.11, 0.70, 0.012, 0.00, 0.30, 1.0),
        l(0.21, 0.88, 0.018, 0.20, 0.40, 0.7),
        l(0.27, 0.99, 0.026, 0.60, 0.40, 1.0),
        l(0.42, 0.98, 0.020, 0.30, 0.35, 0.8),
        l(0.66, 0.97, 0.028, 0.70, 0.40, 1.0),
        l(0.75, 0.93, 0.016, 0.10, 0.40, 0.7),
        l(0.83, 0.80, 0.044, 1.00, 0.50, 1.0),
        l(0.90, 0.58, 0.026, 0.55, 0.45, 0.8),
        l(0.97, 0.36, 0.036, 0.90, 0.55, 1.0),
        l(0.93, 0.92, 0.022, 0.40, 0.40, 1.0),
        l(0.86, 0.47, 0.012, 0.00, 0.30, 0.6),
        l(0.99, 0.75, 0.020, 0.25, 0.45, 0.9),
    ]
};
/// How far a light at depth 1 drifts for the pointer at a screen edge, px.
const DRIFT: f32 = 80.0;
/// The depth that stays put; nearer lights move against the pointer, farther with it.
const FOCUS: f32 = 0.35;

mod snow_imp {
    use super::*;

    #[derive(Default)]
    pub struct Snow {
        pub flakes: RefCell<Vec<Flake>>,
        pub time: Cell<f32>,
        pub snow: Cell<bool>,
        pub bokeh: Cell<bool>,
        /// The pointer relative to the screen's centre, -1…1, eased towards `aim`:
        /// quickly for the near lights, slowly for the far ones.
        pub look: Cell<(f32, f32)>,
        pub look_slow: Cell<(f32, f32)>,
        pub aim: Cell<(f32, f32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Snow {
        const NAME: &'static str = "YamatoSnow";
        type Type = super::Snow;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Snow {}

    impl WidgetImpl for Snow {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let t = self.time.get();
            if self.bokeh.get() {
                let obj = self.obj();
                let (w, h) = (obj.width() as f32, obj.height() as f32);
                let ((fx, fy), (sx, sy)) = (self.look.get(), self.look_slow.get());
                for l in LIGHTS {
                    // Parallax around a focal plane at depth 0.35: lights nearer than
                    // it slide against the pointer, the far ones a little with it, so
                    // they pass each other. Near ones also react sooner.
                    let (lx, ly) = (sx + (fx - sx) * l.depth, sy + (fy - sy) * l.depth);
                    let shift = (l.depth - FOCUS) * DRIFT;
                    let x = l.x * w - lx * shift;
                    let y = l.y * h - ly * shift * 0.6;
                    let r = l.radius * w;
                    let pulse = 0.9 + 0.1 * (t * 0.3 + l.x * 7.0).sin();
                    let (cr, cg, cb) = (1.0, 0.62 + 0.18 * (1.0 - l.warmth), 0.30 + 0.25 * (1.0 - l.warmth));
                    let a = l.alpha * pulse;
                    let stops = [
                        gsk::ColorStop::new(0.0, gdk::RGBA::new(cr, cg, cb, a * 0.75)),
                        gsk::ColorStop::new(0.72, gdk::RGBA::new(cr, cg, cb, a * 0.62)),
                        gsk::ColorStop::new(0.9, gdk::RGBA::new(cr, cg, cb, a * 0.7)),
                        gsk::ColorStop::new(1.0, gdk::RGBA::new(cr, cg, cb, 0.0)),
                    ];
                    let area = graphene::Rect::new(x - r, y - r, 2.0 * r, 2.0 * r);
                    snapshot.append_radial_gradient(&area, &graphene::Point::new(x, y), r, r, 0.0, 1.0, &stops);
                }
            }
            if !self.snow.get() {
                return;
            }
            let flakes = self.flakes.borrow();
            if flakes.is_empty() {
                return;
            }
            let tex = flake_texture();
            // Flakes are sorted by opacity bucket once at allocation, so all 150+
            // flakes render with just 4 opacity groups and 0 RoundedClipNodes.
            let mut idx = 0;
            for (b, &alpha) in FLAKE_BUCKETS.iter().enumerate() {
                let start = idx;
                while idx < flakes.len() && flakes[idx].bucket as usize == b {
                    idx += 1;
                }
                if start == idx {
                    continue;
                }
                snapshot.push_opacity(alpha);
                for f in &flakes[start..idx] {
                    let x = f.x + f.sway * (t * 0.35 + f.phase).sin();
                    snapshot.append_texture(&tex, &graphene::Rect::new(x, f.y, f.size, f.size));
                }
                snapshot.pop();
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let (w, h) = (width as f32, height as f32);
            let mut flakes = self.flakes.borrow_mut();
            let wanted = ((w * h) / 1.0e6 * SNOW_DENSITY) as usize;
            if flakes.len() == wanted {
                return;
            }
            let mut rng = Rng(0x2545_f491_4f6c_dd1d ^ (width as u64) << 20 ^ height as u64);
            let mut built: Vec<Flake> = (0..wanted)
                .map(|_| {
                    // Far flakes: small, faint and slow; a few near ones larger.
                    let near = rng.next();
                    let bucket = (near * FLAKE_BUCKETS.len() as f32).min(FLAKE_BUCKETS.len() as f32 - 1.0) as u8;
                    Flake {
                        x: rng.next() * w,
                        y: rng.next() * h,
                        size: 1.8 + near * near * 3.2,
                        speed: 14.0 + near * 30.0 + rng.next() * 6.0,
                        bucket,
                        sway: 4.0 + rng.next() * 14.0,
                        phase: rng.next() * TAU,
                    }
                })
                .collect();
            built.sort_unstable_by_key(|f| f.bucket);
            *flakes = built;
        }
    }
}

glib::wrapper! {
    pub struct Snow(ObjectSubclass<snow_imp::Snow>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Snow {
    fn new() -> Self {
        glib::Object::new()
    }

    fn step(&self, dt: f32) {
        let imp = self.imp();
        imp.time.set(imp.time.get() + dt);
        // Ease the lights towards where the pointer is: a calm half-second follow.
        let ease = |cell: &Cell<(f32, f32)>, rate: f32| {
            let ((x, y), (ax, ay)) = (cell.get(), imp.aim.get());
            let k = 1.0 - (-dt * rate).exp();
            cell.set((x + (ax - x) * k, y + (ay - y) * k));
        };
        ease(&imp.look, 6.0);
        ease(&imp.look_slow, 1.8);
        let (w, h) = (self.width() as f32, self.height() as f32);
        for f in imp.flakes.borrow_mut().iter_mut() {
            f.y += f.speed * dt;
            if f.y > h + 4.0 {
                f.y = -4.0;
                f.x = (f.x + w * 0.618) % w.max(1.0);
            }
        }
    }
}

struct PointerWatcher {
    /// Returns `None` once the owner is dropped, or `Some(active)`.
    check: Box<dyn Fn() -> Option<bool>>,
    notify: Box<dyn Fn(f64, f64)>,
}

struct PointerHub {
    watchers: RefCell<Vec<PointerWatcher>>,
    in_flight: Cell<bool>,
    last_pos: Cell<Option<(f64, f64)>>,
    timer: RefCell<Option<glib::SourceId>>,
}

thread_local! {
    static POINTER_HUB: RefCell<Option<Rc<PointerHub>>> = const { RefCell::new(None) };
}

fn parse_cursorpos(reply: &str) -> Option<(f64, f64)> {
    let (xs, ys) = reply.trim().split_once(',')?;
    Some((xs.trim().parse().ok()?, ys.trim().parse().ok()?))
}

impl PointerHub {
    fn shared() -> Rc<Self> {
        POINTER_HUB.with(|cell| {
            if let Some(hub) = cell.borrow().as_ref() {
                return hub.clone();
            }
            let hub = Rc::new(Self {
                watchers: RefCell::default(),
                in_flight: Cell::new(false),
                last_pos: Cell::new(None),
                timer: RefCell::default(),
            });
            *cell.borrow_mut() = Some(hub.clone());
            hub
        })
    }

    fn ensure_running(self: &Rc<Self>) {
        if self.timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(Duration::from_millis(50), move || {
            let Some(hub) = weak.upgrade() else { return glib::ControlFlow::Break };
            let mut any_wanted = false;
            hub.watchers.borrow_mut().retain(|w| match (w.check)() {
                None => false,
                Some(active) => {
                    any_wanted |= active;
                    true
                }
            });
            if hub.watchers.borrow().is_empty() {
                hub.timer.take();
                hub.last_pos.set(None);
                return glib::ControlFlow::Break;
            }
            if !any_wanted || !crate::anim::motion().enabled || hub.in_flight.replace(true) {
                return glib::ControlFlow::Continue;
            }
            let weak_reply = Rc::downgrade(&hub);
            glib::spawn_future_local(async move {
                // Plain-text `cursorpos` ("x, y") avoids JSON parsing and runs off the main loop.
                let pos = gio::spawn_blocking(|| {
                    crate::hypr::request("cursorpos").ok().and_then(|r| parse_cursorpos(&r))
                })
                .await
                .ok()
                .flatten();
                let Some(hub) = weak_reply.upgrade() else { return };
                hub.in_flight.set(false);
                let Some((x, y)) = pos else { return };
                if hub.last_pos.replace(Some((x, y))) == Some((x, y)) {
                    return;
                }
                for w in hub.watchers.borrow().iter() {
                    if (w.check)() == Some(true) {
                        (w.notify)(x, y);
                    }
                }
            });
            glib::ControlFlow::Continue
        });
        self.timer.replace(Some(id));
    }
}

/// Tells `f` where the pointer is on `monitor`, -1…1 from its centre each way
/// (Hyprland's `cursorpos`, polled off the main thread on a single shared timer
/// while any watcher is active; elsewhere `f` is never called).
pub(super) fn watch_pointer<W: IsA<glib::Object>>(
    owner: &W,
    monitor: &gdk::Monitor,
    wanted: impl Fn(&W) -> bool + 'static,
    f: impl Fn(&W, (f32, f32)) + 'static,
) {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let weak_check = owner.downgrade();
    let weak_notify = owner.downgrade();
    let geo = monitor.geometry();
    let hub = PointerHub::shared();
    hub.watchers.borrow_mut().push(PointerWatcher {
        check: Box::new(move || weak_check.upgrade().map(|o| wanted(&o))),
        notify: Box::new(move |x, y| {
            let Some(owner) = weak_notify.upgrade() else { return };
            let (w, h) = (f64::from(geo.width().max(1)), f64::from(geo.height().max(1)));
            let fx = ((x - f64::from(geo.x())) / w * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
            let fy = ((y - f64::from(geo.y())) / h * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
            f(&owner, (fx, fy));
        }),
    });
    hub.ensure_running();
}

// ---- feature --------------------------------------------------------------------

struct Dressing {
    windows: Vec<gtk::Window>,
    monitors: Vec<(gdk::Monitor, Rc<Cell<bool>>)>,
}

pub(super) fn preview(meta: &crate::style::Meta) -> gtk::Widget {
    let layers = gtk::Overlay::new();
    if meta.snow || meta.bokeh {
        let snow = Snow::new();
        snow.imp().snow.set(meta.snow);
        snow.imp().bokeh.set(meta.bokeh);
        animate(&snow, 30, None, Snow::step);
        layers.add_overlay(&snow);
    }
    if meta.garland {
        let lights = Garland::new();
        lights.set_size_request(-1, GARLAND_HEIGHT);
        lights.set_valign(gtk::Align::Start);
        lights.set_margin_top(33);
        animate(&lights, 12, None, |g, dt| g.imp().time.set(g.imp().time.get() + dt));
        layers.add_overlay(&lights);
    }
    layers.upcast()
}

pub fn init(shell: &Shell) {
    let current: Rc<RefCell<Option<Dressing>>> = Rc::default();
    let enabled = Rc::new(Cell::new(true));

    let rebuild = {
        let (shell, current, enabled) = (shell.clone(), current.clone(), enabled.clone());
        Rc::new(move || {
            if let Some(old) = current.take() {
                for w in old.windows {
                    w.destroy();
                }
            }
            let meta = shell.style().meta();
            if !enabled.get() || !(meta.garland || meta.snow || meta.bokeh) {
                return;
            }
            let mut windows = Vec::new();
            let mut monitors = Vec::new();
            for monitor in shell.monitors() {
                let covered = Rc::new(Cell::new(is_fullscreen_covered(shell.niri(), &monitor)));
                monitors.push((monitor.clone(), covered.clone()));
                if meta.snow || meta.bokeh {
                    let snow = Snow::new();
                    snow.imp().snow.set(meta.snow);
                    snow.imp().bokeh.set(meta.bokeh);
                    if meta.bokeh {
                        let cov = covered.clone();
                        watch_pointer(&snow, &monitor, move |s| s.is_mapped() && !cov.get(), |snow, at| {
                            snow.imp().aim.set(at)
                        });
                    }
                    let window = layer_window(shell.app(), &monitor, "yamato-snow", &snow);
                    window.set_exclusive_zone(-1);
                    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                        window.set_anchor(edge, true);
                    }
                    animate(&snow, 30, Some(covered.clone()), Snow::step);
                    window.present();
                    windows.push(window);
                }
                if meta.garland {
                    let garland = Garland::new();
                    garland.set_size_request(-1, GARLAND_HEIGHT);
                    // Zone 0: placed under the bar's exclusive zone, taking none itself.
                    let window = layer_window(shell.app(), &monitor, "yamato-garland", &garland);
                    window.set_exclusive_zone(0);
                    for edge in [Edge::Top, Edge::Left, Edge::Right] {
                        window.set_anchor(edge, true);
                    }
                    animate(&garland, 12, Some(covered), |g, dt| {
                        let imp = g.imp();
                        imp.time.set(imp.time.get() + dt);
                    });
                    window.present();
                    windows.push(window);
                }
            }
            current.replace(Some(Dressing { windows, monitors }));
        })
    };
    rebuild();
    let (s, c) = (shell.clone(), current.clone());
    shell.niri().subscribe(move |changed| {
        if (changed.windows || changed.workspaces || changed.layout)
            && let Some(dressing) = c.borrow().as_ref()
        {
            for (monitor, covered) in &dressing.monitors {
                covered.set(is_fullscreen_covered(s.niri(), monitor));
            }
        }
        glib::ControlFlow::Continue
    });
    let r = rebuild.clone();
    shell.style().connect_changed(move |_| {
        r();
        glib::ControlFlow::Continue
    });
    let r = rebuild.clone();
    shell.display().monitors().connect_items_changed(move |_, _, _, _| r());

    let (r, e) = (rebuild.clone(), enabled.clone());
    shell.register_command("winter", "[on|off|toggle]  the style's garland and snow for this session", move |_, args| {
        let on = match args.first().map(String::as_str) {
            None => return Ok(if e.get() { "on".into() } else { "off".into() }),
            Some("on") => true,
            Some("off") => false,
            Some("toggle") => !e.get(),
            Some(other) => return Err(format!("unknown argument `{other}`")),
        };
        e.set(on);
        r();
        Ok(if on { "on".into() } else { "off".into() })
    });
}
