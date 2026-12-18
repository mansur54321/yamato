//! Spring animations on the GTK frame clock, i.e. at the monitor's refresh rate
//! (200 Hz on DP-1). A spring only holds a tick callback while it moves, so idle
//! UI renders nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{glib, prelude::*};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct SpringParams {
    pub stiffness: f64,
    /// Damping ratio: 1.0 is critical (no overshoot), below 1.0 bounces.
    pub damping: f64,
}

impl SpringParams {
    pub const fn new(stiffness: f64, damping: f64) -> Self {
        Self { stiffness, damping }
    }

    fn valid(self) -> bool {
        self.stiffness.is_finite() && self.stiffness > 0.0 && self.damping.is_finite() && self.damping > 0.0
    }
}

/// Motion vocabulary shared by all features; every style tunes the values.
#[derive(Clone, Copy, Debug)]
pub enum Motion {
    /// Small feedback: hover, indicators, counters.
    Quick,
    /// Panels and drawers opening and closing.
    Panel,
    /// Playful arrivals: rank slam, notification pop-in.
    Pop,
    /// Slow ambient change: progress, colour fades.
    Calm,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default)]
pub struct MotionSet {
    pub quick: SpringParams,
    pub panel: SpringParams,
    pub pop: SpringParams,
    pub calm: SpringParams,
    /// Miku surface transitions and accents.
    pub glass: bool,
    /// Only the Miku theme has the moving highlight, including in previews.
    #[serde(skip)]
    pub highlight: bool,
    /// `false` makes every animation jump to its target.
    pub enabled: bool,
}

impl Default for MotionSet {
    fn default() -> Self {
        Self {
            quick: SpringParams::new(900.0, 1.0),
            panel: SpringParams::new(520.0, 0.86),
            pop: SpringParams::new(700.0, 0.55),
            calm: SpringParams::new(160.0, 1.0),
            glass: false,
            highlight: false,
            enabled: true,
        }
    }
}

thread_local! {
    static MOTION: Cell<MotionSet> = Cell::new(MotionSet::default());
    static GAME: Cell<bool> = const { Cell::new(false) };
}

pub fn set_motion(theme: &str, set: MotionSet) {
    // TOML accepts infinities and NaNs. An undamped spring would keep
    // a closing panel mapped indefinitely.
    let defaults = MotionSet::default();
    let check = |p: SpringParams, fallback| if p.valid() { p } else { fallback };
    let glass = theme == "miku" && set.glass && set.enabled;
    MOTION.with(|m| m.set(MotionSet {
        quick: check(set.quick, defaults.quick),
        panel: check(set.panel, defaults.panel),
        pop: check(set.pop, defaults.pop),
        calm: check(set.calm, defaults.calm),
        glass,
        highlight: glass,
        enabled: set.enabled,
    }));
    sync_gtk();
}

// Keep the theme intact across a preview or reload during a game.
pub fn set_game_mode(on: bool) -> bool {
    if GAME.replace(on) == on { return false; }
    sync_gtk();
    true
}

pub fn is_game_mode() -> bool {
    GAME.with(Cell::get)
}

fn sync_gtk() {
    if gtk::is_initialized_main_thread() && let Some(settings) = gtk::Settings::default()
        && settings.is_gtk_enable_animations() != motion().enabled
    {
        settings.set_gtk_enable_animations(motion().enabled);
    }
}

/// A mapped widget may outlive the animation setting it was created with.
pub fn watch_enabled(widget: &impl IsA<gtk::Widget>, update: impl Fn(bool) + 'static) {
    let settings = widget.settings();
    let signal = Cell::new(Some(settings.connect_gtk_enable_animations_notify(move |s| {
        update(s.is_gtk_enable_animations());
    })));
    widget.connect_destroy(move |_| {
        if let Some(id) = signal.take() { settings.disconnect(id); }
    });
}

pub fn has_lens() -> bool {
    MOTION.get().highlight
}

pub fn motion() -> MotionSet {
    let mut set = MOTION.get();
    if GAME.get() {
        set.enabled = false;
        set.glass = false;
        set.highlight = false;
    }
    set
}

pub fn params(kind: Motion) -> SpringParams {
    let set = motion();
    match kind {
        Motion::Quick => set.quick,
        Motion::Panel => set.panel,
        Motion::Pop => set.pop,
        Motion::Calm => set.calm,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub value: f64,
    pub velocity: f64,
    pub target: f64,
}

impl Spring {
    /// Advances by `dt` seconds with the closed-form damped-oscillator solution, so
    /// the motion is the same at 60, 144 or 200 Hz and never explodes on long frames.
    pub fn step(&mut self, p: SpringParams, dt: f64) {
        let w0 = p.stiffness.max(1.0).sqrt();
        let z = p.damping.max(0.0);
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let (x, v);
        if (z - 1.0).abs() < 1e-6 {
            let c = v0 + w0 * x0;
            let e = (-w0 * dt).exp();
            x = (x0 + c * dt) * e;
            v = (c - w0 * (x0 + c * dt)) * e;
        } else if z < 1.0 {
            let wd = w0 * (1.0 - z * z).sqrt();
            let b = (v0 + z * w0 * x0) / wd;
            let e = (-z * w0 * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            x = e * (x0 * c + b * s);
            v = e * ((b * wd - z * w0 * x0) * c - (x0 * wd + z * w0 * b) * s);
        } else {
            let r = w0 * (z * z - 1.0).sqrt();
            let (r1, r2) = (-z * w0 + r, -z * w0 - r);
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            let c1 = x0 - c2;
            let (e1, e2) = ((r1 * dt).exp(), (r2 * dt).exp());
            x = c1 * e1 + c2 * e2;
            v = c1 * r1 * e1 + c2 * r2 * e2;
        }
        self.value = self.target + x;
        self.velocity = v;
    }

    pub fn settled(&self, epsilon: f64) -> bool {
        (self.value - self.target).abs() < epsilon && self.velocity.abs() < epsilon * 10.0
    }
}

type UpdateFn = Rc<dyn Fn(f64)>;

struct Inner {
    widget: glib::WeakRef<gtk::Widget>,
    spring: Cell<Spring>,
    motion: Cell<Motion>,
    epsilon: Cell<f64>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    last_frame: Cell<i64>,
    on_update: RefCell<Option<UpdateFn>>,
    on_done: RefCell<Option<Box<dyn FnOnce()>>>,
}

/// One animated value bound to a widget's frame clock. Retargeting mid-flight keeps
/// the current velocity, so interrupted animations stay continuous.
#[derive(Clone)]
pub struct Anim(Rc<Inner>);

impl Anim {
    pub fn new(widget: &impl IsA<gtk::Widget>, value: f64, motion: Motion) -> Self {
        Self(Rc::new(Inner {
            widget: widget.upcast_ref::<gtk::Widget>().downgrade(),
            spring: Cell::new(Spring { value, velocity: 0.0, target: value }),
            motion: Cell::new(motion),
            epsilon: Cell::new(0.001),
            tick: RefCell::new(None),
            last_frame: Cell::new(0),
            on_update: RefCell::new(None),
            on_done: RefCell::new(None),
        }))
    }

    /// Settle threshold in value units (default 0.001; use ~0.05 for pixel values).
    pub fn with_epsilon(self, epsilon: f64) -> Self {
        self.0.epsilon.set(epsilon);
        self
    }

    /// Called on every frame with the current value (replaces any previous callback).
    pub fn connect_update(&self, f: impl Fn(f64) + 'static) {
        *self.0.on_update.borrow_mut() = Some(Rc::new(f));
    }

    pub fn value(&self) -> f64 {
        self.0.spring.get().value
    }

    pub fn velocity(&self) -> f64 {
        self.0.spring.get().velocity
    }

    pub fn target(&self) -> f64 {
        self.0.spring.get().target
    }

    pub fn is_running(&self) -> bool {
        self.0.tick.borrow().is_some()
    }

    pub fn set_motion(&self, motion: Motion) {
        self.0.motion.set(motion);
    }

    pub fn animate_to(&self, target: f64) {
        self.0.on_done.borrow_mut().take();
        self.retarget(target);
    }

    /// Like `animate_to`, then runs `done` once the spring settles (or immediately
    /// when the widget is not mapped or animations are off).
    pub fn animate_to_then(&self, target: f64, done: impl FnOnce() + 'static) {
        *self.0.on_done.borrow_mut() = Some(Box::new(done));
        self.retarget(target);
    }

    /// Adds velocity (units per second) without moving the target: shakes and slams.
    pub fn impulse(&self, velocity: f64) {
        let mut s = self.0.spring.get();
        s.velocity += velocity;
        self.0.spring.set(s);
        self.start();
    }

    /// Sets the value immediately, cancelling any motion.
    pub fn jump(&self, value: f64) {
        self.stop();
        self.0.spring.set(Spring { value, velocity: 0.0, target: value });
        self.emit(value);
        self.finish();
    }

    fn retarget(&self, target: f64) {
        let mut s = self.0.spring.get();
        let eps = self.0.epsilon.get();
        if !self.is_running() && (s.value - target).abs() < eps * 0.5 && s.velocity.abs() < eps * 5.0 {
            if s.value != target || s.velocity != 0.0 {
                s.value = target;
                s.target = target;
                s.velocity = 0.0;
                self.0.spring.set(s);
                self.emit(target);
            }
            self.finish();
            return;
        }
        s.target = target;
        self.0.spring.set(s);
        self.start();
    }

    fn start(&self) {
        let Some(widget) = self.0.widget.upgrade() else {
            return;
        };
        if !motion().enabled || !widget.is_mapped() {
            self.jump(self.target());
            return;
        }
        if self.is_running() {
            return;
        }
        // Keep GTK's frame scheduling, but measure elapsed time directly.
        // Wayland can deliver evenly spaced frames while GDK's estimated
        // timestamps alternate between nearly zero and several intervals.
        self.0.last_frame.set(glib::monotonic_time());
        let weak = Rc::downgrade(&self.0);
        let id = widget.add_tick_callback(move |_, _| match weak.upgrade() {
            Some(inner) => Anim(inner).frame(glib::monotonic_time()),
            None => glib::ControlFlow::Break,
        });
        *self.0.tick.borrow_mut() = Some(id);
    }

    fn frame(&self, now: i64) -> glib::ControlFlow {
        if !motion().enabled || self.0.widget.upgrade().is_none_or(|w| !w.is_mapped()) {
            self.0.tick.borrow_mut().take();
            let target = self.target();
            self.0.spring.set(Spring { value: target, velocity: 0.0, target });
            self.emit(target);
            self.finish();
            return glib::ControlFlow::Break;
        }
        let last = self.0.last_frame.replace(now);
        let dt = if last == 0 { 0.0 } else { ((now - last) as f64 / 1e6).clamp(0.0, 0.05) };
        if dt == 0.0 {
            return glib::ControlFlow::Continue;
        }
        let mut s = self.0.spring.get();
        s.step(params(self.0.motion.get()), dt);
        // A dismissing surface is gone on the first crossing of zero. A
        // negative overshoot would leave its last buffer on screen until rest.
        let gone = s.target == 0. && s.value <= 0. && s.velocity < 0. && self.0.on_done.borrow().is_some();
        let settled = gone || s.settled(self.0.epsilon.get());
        if settled {
            s.value = s.target;
            s.velocity = 0.0;
        }
        self.0.spring.set(s);
        if !settled {
            self.emit(s.value);
            return glib::ControlFlow::Continue;
        }
        // A final update may start another animation with its own callback.
        self.0.tick.borrow_mut().take();
        let done = self.0.on_done.borrow_mut().take();
        self.emit(s.value);
        if let Some(done) = done { done(); }
        glib::ControlFlow::Break
    }

    fn stop(&self) {
        if let Some(id) = self.0.tick.borrow_mut().take() {
            id.remove();
        }
    }

    fn emit(&self, value: f64) {
        let f = self.0.on_update.borrow().clone();
        if let Some(f) = f {
            f(value);
        }
    }

    fn finish(&self) {
        let done = self.0.on_done.borrow_mut().take();
        if let Some(done) = done {
            done();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p: SpringParams, hz: f64) -> (f64, f64) {
        let mut s = Spring { value: 0.0, velocity: 0.0, target: 1.0 };
        let mut peak: f64 = 0.0;
        for _ in 0..(hz as usize) {
            s.step(p, 1.0 / hz);
            peak = peak.max(s.value);
        }
        (s.value, peak)
    }

    #[test]
    fn frame_rate_independent() {
        for p in [SpringParams::new(500.0, 0.6), SpringParams::new(500.0, 1.0), SpringParams::new(300.0, 1.4)] {
            let (a, pa) = run(p, 60.0);
            let (b, pb) = run(p, 200.0);
            assert!((a - b).abs() < 1e-9 && (pa - pb).abs() < 0.05, "{p:?}");
            assert!((a - 1.0).abs() < 1e-3, "{p:?} did not settle: {a}");
        }
    }

    #[test]
    fn invalid_theme_parameters_cannot_keep_a_panel_open() {
        let original = motion();
        set_motion("", MotionSet {
            panel: SpringParams::new(500.0, 0.0),
            quick: SpringParams::new(f64::INFINITY, 1.0),
            pop: SpringParams::new(400.0, f64::NAN),
            ..original
        });
        assert_eq!(motion().panel, MotionSet::default().panel);
        assert_eq!(motion().quick, MotionSet::default().quick);
        assert_eq!(motion().pop, MotionSet::default().pop);
        set_motion("", original);
    }

    #[test]
    fn only_miku_can_enable_glass_and_the_pointer_highlight() {
        let set = MotionSet { glass: true, ..MotionSet::default() };
        for name in ["miku", "yuki", "ii", "custom", "miku", "akane", "kami", "yoru"] {
            set_motion(name, set);
            assert_eq!(motion().highlight, name == "miku");
            assert_eq!(motion().glass, name == "miku");
        }
        set_motion("miku", MotionSet { enabled: false, ..set });
        assert!(!motion().highlight);
        set_motion("miku", MotionSet::default());
        assert!(!motion().highlight);
    }

    #[test]
    fn game_mode_overrides_the_current_theme_even_while_previewing() {
        let set = MotionSet { glass: true, ..MotionSet::default() };
        set_motion("miku", set);
        assert!(motion().highlight);
        set_game_mode(true);
        for theme in ["miku", "yoru", "miku"] {
            set_motion(theme, set);
            assert!(!motion().enabled && !motion().highlight && !motion().glass);
        }
        set_game_mode(false);
        assert!(motion().enabled && motion().highlight);
        set_game_mode(true);
        set_motion("miku", MotionSet { enabled: false, ..set });
        set_game_mode(false);
        assert!(!motion().enabled);
        set_motion("", MotionSet::default());
    }

    #[test]
    fn damping_controls_overshoot() {
        assert!(run(SpringParams::new(600.0, 0.5), 200.0).1 > 1.1);
        assert!(run(SpringParams::new(600.0, 1.0), 200.0).1 <= 1.0 + 1e-9);
    }
}
