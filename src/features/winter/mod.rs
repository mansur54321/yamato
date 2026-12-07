//! Winter dressing for styles that ask for it in meta.toml: `garland = true`
//! hangs a string of warm bulbs under the bar, `snow = true` lets a light snow
//! fall over the wallpaper. Both live on the Bottom layer, above the wallpaper
//! and under every window, take no input and no room: they only show where the
//! desktop does. The garland twinkles at 12 frames a second, the snow falls at
//! 30; both are driven by the frame clock, which the compositor stops while
//! they are hidden (a fullscreen window over them, a sleeping monitor).
//! `bokeh = true` adds big soft out-of-focus lights in front of the wallpaper
//! that drift with the pointer, the near ones further, as if seen in depth.
//! `yamato msg winter [on|off|toggle]` switches all of them for the session.

use std::cell::{Cell, RefCell};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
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

/// Redraws `widget` `fps` times a second; `step` gets the seconds since the last
/// frame. A timer, not a tick callback: the frame clock ticks at the monitor's
/// rate (200 Hz here) and every tick wakes the shell. A widget the compositor
/// does not show is not drawn, so a hidden one costs only the timer.
fn animate(widget: &gtk::Widget, fps: u32, step: impl Fn(f32) + 'static) {
    let last = Cell::new(Instant::now());
    let weak = widget.downgrade();
    glib::timeout_add_local(Duration::from_secs_f64(1.0 / f64::from(fps)), move || {
        let Some(widget) = weak.upgrade() else { return glib::ControlFlow::Break };
        let now = Instant::now();
        // After a pause the world does not jump ahead.
        step(now.duration_since(last.replace(now)).as_secs_f32().min(0.1));
        if widget.is_mapped() {
            widget.queue_draw();
        }
        glib::ControlFlow::Continue
    });
}

// ---- garland --------------------------------------------------------------------

mod garland_imp {
    use super::*;

    #[derive(Default)]
    pub struct Garland {
        pub time: Cell<f32>,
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
            let w = obj.width() as f32;
            let h = obj.height() as f32;
            if w <= 0.0 {
                return;
            }
            let t = self.time.get();
            let wire = gdk::RGBA::new(0.16, 0.12, 0.10, 0.85);
            let spans = (w / SPAN).ceil() as usize;
            let span = w / spans as f32;
            let sag = h * 0.42;
            let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
            for s in 0..spans {
                let x0 = s as f32 * span;
                // The wire: short segments along a gentle parabola.
                let steps = 24;
                for i in 0..steps {
                    let u = i as f32 / steps as f32;
                    let x = x0 + u * span;
                    let y = 1.5 + sag * 4.0 * u * (1.0 - u);
                    snapshot.append_color(&wire, &graphene::Rect::new(x, y, span / steps as f32 + 0.5, 1.2));
                }
                for b in 0..BULBS_PER_SPAN {
                    let u = (b as f32 + 0.5) / BULBS_PER_SPAN as f32;
                    let x = x0 + u * span;
                    let y = 1.5 + sag * 4.0 * u * (1.0 - u) + 1.0;
                    let (r, g, bl) = BULB_COLORS[(s * BULBS_PER_SPAN + b) % BULB_COLORS.len()];
                    // Each bulb breathes slowly at its own pace; now and then one
                    // flickers a little brighter.
                    let speed = 0.25 + rng.next() * 0.35;
                    let phase = rng.next() * TAU;
                    let glow = 0.62 + 0.38 * (0.5 + 0.5 * (t * speed * TAU + phase).sin());
                    let base = gdk::RGBA::new(r, g, bl, 1.0);
                    let halo = 7.0 + 2.0 * glow;
                    let center = graphene::Point::new(x, y + 5.0);
                    let stops = [
                        gsk::ColorStop::new(0.0, gdk::RGBA::new(r, g, bl, 0.42 * glow)),
                        gsk::ColorStop::new(1.0, gdk::RGBA::new(r, g, bl, 0.0)),
                    ];
                    let area = graphene::Rect::new(x - halo, y + 5.0 - halo, 2.0 * halo, 2.0 * halo);
                    snapshot.append_radial_gradient(&area, &center, halo, halo, 0.0, 1.0, &stops);
                    // The cap, then the bulb: a small rounded drop.
                    snapshot.append_color(&gdk::RGBA::new(0.20, 0.16, 0.13, 1.0), &graphene::Rect::new(x - 1.5, y, 3.0, 2.0));
                    let bulb = graphene::Rect::new(x - 2.5, y + 1.5, 5.0, 7.0);
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bulb, 2.5));
                    snapshot.append_color(
                        &gdk::RGBA::new(
                            base.red() * (0.55 + 0.45 * glow),
                            base.green() * (0.55 + 0.45 * glow),
                            base.blue() * (0.55 + 0.45 * glow),
                            1.0,
                        ),
                        &bulb,
                    );
                    snapshot.pop();
                }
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

#[derive(Clone, Copy)]
pub struct Flake {
    x: f32,
    y: f32,
    size: f32,
    speed: f32,
    alpha: f32,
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
            for f in self.flakes.borrow().iter() {
                let x = f.x + f.sway * (t * 0.35 + f.phase).sin();
                let rect = graphene::Rect::new(x, f.y, f.size, f.size);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, f.size / 2.0));
                snapshot.append_color(&gdk::RGBA::new(0.96, 0.97, 1.0, f.alpha), &rect);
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
            *flakes = (0..wanted)
                .map(|_| {
                    // Far flakes: small, faint and slow; a few near ones larger.
                    let near = rng.next();
                    Flake {
                        x: rng.next() * w,
                        y: rng.next() * h,
                        size: 1.8 + near * near * 3.2,
                        speed: 14.0 + near * 30.0 + rng.next() * 6.0,
                        alpha: 0.35 + near * 0.5,
                        sway: 4.0 + rng.next() * 14.0,
                        phase: rng.next() * TAU,
                    }
                })
                .collect();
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

/// Tells `f` where the pointer is on `monitor`, -1…1 from its centre each way
/// (Hyprland's `cursorpos`, asked 20 times a second while `owner` lives and
/// `wanted` says so; elsewhere `f` is never called).
pub(super) fn watch_pointer<W: IsA<glib::Object>>(
    owner: &W,
    monitor: &gdk::Monitor,
    wanted: impl Fn(&W) -> bool + 'static,
    f: impl Fn(&W, (f32, f32)) + 'static,
) {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let weak = owner.downgrade();
    let geo = monitor.geometry();
    glib::timeout_add_local(Duration::from_millis(50), move || {
        let Some(owner) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !wanted(&owner) {
            return glib::ControlFlow::Continue;
        }
        let Ok(reply) = crate::hypr::request("j/cursorpos") else { return glib::ControlFlow::Continue };
        let Ok(pos) = serde_json::from_str::<serde_json::Value>(&reply) else { return glib::ControlFlow::Continue };
        let (Some(x), Some(y)) = (pos["x"].as_f64(), pos["y"].as_f64()) else { return glib::ControlFlow::Continue };
        let (w, h) = (f64::from(geo.width().max(1)), f64::from(geo.height().max(1)));
        let fx = ((x - f64::from(geo.x())) / w * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
        let fy = ((y - f64::from(geo.y())) / h * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
        f(&owner, (fx, fy));
        glib::ControlFlow::Continue
    });
}

// ---- feature --------------------------------------------------------------------

struct Dressing {
    windows: Vec<gtk::Window>,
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
            for monitor in shell.monitors() {
                if meta.snow || meta.bokeh {
                    let snow = Snow::new();
                    snow.imp().snow.set(meta.snow);
                    snow.imp().bokeh.set(meta.bokeh);
                    if meta.bokeh {
                        watch_pointer(&snow, &monitor, |_| true, |snow, at| snow.imp().aim.set(at));
                    }
                    let window = layer_window(shell.app(), &monitor, "yamato-snow", &snow);
                    window.set_exclusive_zone(-1);
                    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                        window.set_anchor(edge, true);
                    }
                    let s = snow.clone();
                    animate(snow.upcast_ref(), 30, move |dt| s.step(dt));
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
                    let g = garland.clone();
                    animate(garland.upcast_ref(), 12, move |dt| {
                        let imp = g.imp();
                        imp.time.set(imp.time.get() + dt);
                    });
                    window.present();
                    windows.push(window);
                }
            }
            current.replace(Some(Dressing { windows }));
        })
    };
    rebuild();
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
