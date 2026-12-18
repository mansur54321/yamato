//! The game overlay (Super+G), after quickshell ii's: a full-screen layer with a
//! taskbar of seven widgets (crosshair, MangoHud FPS limit, floating image,
//! recorder, resources, notes, volume mixer). Widgets are dragged and resized
//! freely; a pinned one stays on screen when the overlay closes, click-through
//! unless switched to clickable. Layout and pins live in `state.rs`.

mod crosshair;
mod fps;
mod frame;
mod image;
mod notes;
mod recorder;
pub(super) mod resources;
mod state;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::Timelike;
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::app::Shell;
use crate::features::audio::{self, pulse::Audio};
use crate::features::power::Power;
use crate::features::system::Stats;
use crate::util::{self, Subscribers};
use frame::{Frame, Kind, MARGIN, set_class};
use state::State;

/// The taskbar, in this order.
const KINDS: [Kind; 7] = [
    Kind { id: "crosshair", title: m!("Crosshair"), icon: "point_scan", min: (0, 0), resizable: false, center_button: true, clickable: false, card: false },
    Kind { id: "fpsLimiter", title: "MangoHud FPS", icon: "animation", min: (275, 100), resizable: true, center_button: false, clickable: true, card: true },
    Kind { id: "floatingImage", title: m!("Image"), icon: "imagesmode", min: (0, 0), resizable: false, center_button: false, clickable: false, card: true },
    Kind { id: "recorder", title: m!("Screenshots and recording"), icon: "screen_record", min: (310, 130), resizable: true, center_button: false, clickable: true, card: true },
    Kind { id: "resources", title: m!("System load"), icon: "browse_activity", min: (300, 200), resizable: true, center_button: false, clickable: true, card: true },
    Kind { id: "notes", title: m!("Notes"), icon: "note_stack", min: (300, 200), resizable: true, center_button: true, clickable: true, card: true },
    Kind { id: "volumeMixer", title: m!("Mixer"), icon: "volume_up", min: (300, 380), resizable: true, center_button: false, clickable: true, card: true },
];

/// The closing fade, before the window or the unpinned widgets go.
const FADE: Duration = Duration::from_millis(160);
/// A press on the empty screen that moves less than this closes the overlay.
const CLICK_SLOP: f64 = 4.0;
const LOW_BATTERY: f64 = 20.0;

/// `[overlay]` in config.toml.
#[derive(Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
struct Config {
    /// A file or an http(s) URL.
    floating_image: String,
    /// Pinned click-through widgets while the overlay is closed.
    clickthrough_opacity: f64,
    darken_screen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { floating_image: String::new(), clickthrough_opacity: 0.8, darken_screen: true }
    }
}

enum DragMode {
    Move,
    Resize { left: bool, top: bool },
    /// On the empty screen: a click there closes the overlay.
    Dismiss,
}

struct Drag {
    mode: DragMode,
    id: &'static str,
    start: state::Place,
    moved: bool,
}

struct Overlay {
    me: Weak<Overlay>,
    shell: Shell,
    cfg: RefCell<Config>,
    /// `[crosshair] code` the crosshair widget was drawn from.
    crosshair_code: RefCell<String>,
    window: gtk::Window,
    root: gtk::Overlay,
    canvas: gtk::Fixed,
    taskbar: gtk::Box,
    toggles: RefCell<Vec<(&'static str, gtk::Button)>>,
    clock: gtk::Label,
    clock_timer: RefCell<Option<glib::SourceId>>,
    frames: RefCell<HashMap<&'static str, Rc<Frame>>>,
    state: RefCell<State>,
    /// Widgets without a saved place that start centred (the crosshair).
    fresh: RefCell<Vec<String>>,
    open: Cell<bool>,
    /// The closing fade is running.
    fading: Cell<bool>,
    fade_timer: RefCell<Option<glib::SourceId>>,
    release: RefCell<Option<glib::SourceId>>,
    /// The input region last given to the surface; `None` is the whole surface.
    region: RefCell<Option<Option<Vec<[i32; 4]>>>>,
    region_dirty: Cell<bool>,
    battery_refresh: RefCell<Option<Box<dyn Fn()>>>,
    drag: RefCell<Option<Drag>>,
    closed: Subscribers<()>,
}

pub fn init(shell: &Shell) {
    let slot: Rc<OnceCell<Rc<Overlay>>> = Rc::new(OnceCell::new());
    let get = {
        let (shell, slot) = (shell.clone(), slot.clone());
        Rc::new(move || slot.get_or_init(|| Overlay::new(&shell)).clone())
    };
    let get_overlay = get.clone();
    shell.register_command("overlay", "[toggle|open|close]  the game overlay (Super+G)", move |_, args| {
        let open = match args.first().map(String::as_str) {
            None | Some("toggle") => !slot.get().is_some_and(|o| o.open.get()),
            Some("open") => true,
            Some("close") => false,
            Some(other) => return Err(format!("unknown argument `{other}`, try toggle, open or close")),
        };
        if !open && slot.get().is_none() {
            return Ok(String::new());
        }
        get_overlay().set_open(open);
        Ok(String::new())
    });
    let get_crosshair = get.clone();
    shell.register_command("crosshair", "[on|off]  the overlay crosshair, pinned on screen", move |_, args| {
        let o = get_crosshair();
        let now = {
            let state = o.state.borrow();
            state.is_open("crosshair") && state.place("crosshair").pinned
        };
        let on = match args {
            [] => !now,
            [a] if a == "on" => true,
            [a] if a == "off" => false,
            _ => return Err("usage: crosshair [on|off]".into()),
        };
        {
            let mut state = o.state.borrow_mut();
            state.open.retain(|id| id != "crosshair");
            if on {
                state.open.push("crosshair".into());
                state.place_mut("crosshair").pinned = true;
            }
            state.save();
        }
        o.sync();
        Ok(if on { "on" } else { "off" }.into())
    });
    // Only instantiate the full-screen overlay at startup if a pinned widget needs restoring.
    let (saved, _) = State::load();
    if saved.open.iter().any(|id| saved.place(id).pinned) {
        glib::idle_add_local_once(move || get().sync());
    }
}

fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// Keep the strip near the top centre without covering a card's title or
/// close button. The saved positions of the cards stay independent of it.
fn toolbar(width: i32, height: i32, w: i32, h: i32, cards: &[gdk::Rectangle]) -> gdk::Rectangle {
    let mid = ((width - w) / 2).max(0);
    let top = 64.min((height - h).max(0));
    let mut best = gdk::Rectangle::new(mid, top, w, h);
    let mut score = (i64::MAX, i32::MAX, i32::MAX);
    for y in std::iter::once(top).chain(cards.iter().map(|c| c.y() + c.height() + 6)) {
        if y < top || y + h > height { continue; }
        let edges = cards.iter().flat_map(|c| [c.x() - w - 6, c.x() + c.width() + 6]);
        for x in std::iter::once(mid).chain(edges) {
            if x < 0 || x + w > width { continue; }
            let rect = gdk::Rectangle::new(x, y, w, h);
            let area = cards.iter().filter_map(|c| rect.intersect(c))
                .map(|r| i64::from(r.width()) * i64::from(r.height())).sum::<i64>();
            let cost = (area, y, (x - mid).abs());
            if cost < score {
                best = rect;
                score = cost;
            }
        }
    }
    best
}

impl Overlay {
    fn new(shell: &Shell) -> Rc<Self> {
        let cfg: Config = crate::config::section("overlay");
        let scrim = gtk::Box::builder().hexpand(true).vexpand(true).css_classes(["overlay-scrim"]).build();
        let canvas = gtk::Fixed::builder().hexpand(true).vexpand(true).css_classes(["overlay-canvas"]).build();
        let taskbar = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .css_classes(["overlay-taskbar"])
            .build();
        let root = gtk::Overlay::builder().child(&scrim).css_classes(["overlay-root"]).build();
        if cfg.darken_screen {
            root.add_css_class("dark");
        }
        root.add_overlay(&canvas);
        root.add_overlay(&taskbar);
        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-overlay"])
            .child(&root)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some("yamato-overlay"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let (state, fresh) = State::load();
        let overlay = Rc::new_cyclic(|me| Overlay {
            me: me.clone(),
            shell: shell.clone(),
            cfg: RefCell::new(cfg),
            crosshair_code: RefCell::new(crosshair::code()),
            window,
            root,
            canvas,
            taskbar,
            toggles: RefCell::default(),
            clock: gtk::Label::builder().css_classes(["overlay-clock"]).build(),
            clock_timer: RefCell::default(),
            frames: RefCell::default(),
            state: RefCell::new(state),
            fresh: RefCell::new(fresh),
            open: Cell::new(false),
            fading: Cell::new(false),
            fade_timer: RefCell::default(),
            release: RefCell::default(),
            region: RefCell::default(),
            region_dirty: Cell::new(true),
            battery_refresh: RefCell::default(),
            drag: RefCell::default(),
            closed: Subscribers::default(),
        });
        overlay.build_taskbar();
        overlay.connect_input();
        let weak = Rc::downgrade(&overlay);
        crate::config::connect_changed(move || match weak.upgrade() {
            Some(o) => {
                o.reconfigure();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        overlay
    }

    /// `[overlay]` or `[crosshair]` changed: the scrim and the opacity follow at
    /// once, and a widget drawn from a changed value is built again where it is.
    fn reconfigure(&self) {
        let fresh: Config = crate::config::section("overlay");
        let code = crosshair::code();
        let old = self.cfg.replace(fresh.clone());
        let old_code = self.crosshair_code.replace(code.clone());
        if fresh.darken_screen {
            self.root.add_css_class("dark");
        } else {
            self.root.remove_css_class("dark");
        }
        let mut stale = Vec::new();
        if old.floating_image != fresh.floating_image {
            stale.push("floatingImage");
        }
        if old_code != code {
            stale.push("crosshair");
        }
        for id in stale {
            if let Some(frame) = self.frames.borrow_mut().remove(id) {
                self.canvas.remove(&frame.outer);
            }
        }
        self.sync();
    }

    fn build_taskbar(self: &Rc<Self>) {
        let weak = self.me.clone();
        self.root.connect_get_child_position(move |root, child| {
            if !child.has_css_class("overlay-taskbar") { return None; }
            let overlay = weak.upgrade()?;
            let w = child.measure(gtk::Orientation::Horizontal, -1).1;
            let h = child.measure(gtk::Orientation::Vertical, w).1;
            let cards = overlay.frames.borrow().values().filter(|f| f.outer.is_visible()).map(|f| {
                let (x, y) = overlay.canvas.child_position(&f.outer);
                let width = f.outer.measure(gtk::Orientation::Horizontal, -1).1;
                let height = f.outer.measure(gtk::Orientation::Vertical, width).1;
                gdk::Rectangle::new(x.round() as i32, y.round() as i32, width, height)
            }).collect::<Vec<_>>();
            Some(toolbar(root.width(), root.height(), w, h, &cards))
        });
        let mut toggles = Vec::new();
        for kind in &KINDS {
            let button = gtk::Button::builder()
                .child(&util::icon(kind.icon))
                .tooltip_text(crate::i18n::tr(kind.title))
                .focus_on_click(false)
                .css_classes(["overlay-toggle"])
                .build();
            let weak = self.me.clone();
            let id = kind.id;
            button.connect_clicked(move |_| {
                if let Some(o) = weak.upgrade() {
                    o.toggle_widget(id);
                }
            });
            self.taskbar.append(&button);
            toggles.push((kind.id, button));
        }
        self.toggles.replace(toggles);
        self.taskbar.append(&gtk::Box::builder().css_classes(["separator", "overlay-taskbar-separator"]).build());
        self.taskbar.append(&self.clock);

        let Some(power) = self.shell.get::<Power>() else { return };
        let battery = gtk::Box::builder().css_classes(["overlay-battery"]).build();
        let separator = gtk::Box::builder().css_classes(["separator", "overlay-taskbar-separator"]).build();
        let glyph = util::icon("battery_full");
        let percent = gtk::Label::new(None);
        battery.append(&glyph);
        battery.append(&percent);
        self.taskbar.append(&separator);
        self.taskbar.append(&battery);
        let show = Rc::new(move |b: &crate::features::power::BatState| {
            separator.set_visible(b.present);
            battery.set_visible(b.present);
            glyph.set_label(if b.charging() { "bolt" } else { "battery_full" });
            percent.set_label(&format!("{}%", b.percent.round() as i32));
            set_class(&battery, "low", b.percent <= LOW_BATTERY && !b.charging());
        });
        show(&power.battery());
        {
            let (power_ref, show_ref) = (power.clone(), show.clone());
            *self.battery_refresh.borrow_mut() = Some(Box::new(move || show_ref(&power_ref.battery())));
        }
        let weak = self.me.clone();
        power.connect_battery(move |b| {
            let Some(o) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if o.open.get() {
                show(b);
            }
            glib::ControlFlow::Continue
        });
    }

    fn connect_input(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(o) if key == gdk::Key::Escape && o.open.get() => {
                o.set_open(false);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);

        // Presses that no widget took: moving and resizing widgets, or a click on
        // the empty screen.
        let drag = gtk::GestureDrag::builder().button(0).build();
        let weak = self.me.clone();
        drag.connect_drag_begin(move |g, x, y| {
            let Some(o) = weak.upgrade() else { return };
            if !matches!(g.current_button(), 1 | 3) || !o.begin_drag(x, y) {
                g.set_state(gtk::EventSequenceState::Denied);
            }
        });
        let weak = self.me.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(o) = weak.upgrade() {
                o.update_drag(dx, dy);
            }
        });
        let weak = self.me.clone();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(o) = weak.upgrade() {
                o.end_drag();
            }
        });
        self.canvas.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        let weak = self.me.clone();
        motion.connect_motion(move |_, x, y| {
            let Some(o) = weak.upgrade() else { return };
            let cursor = match o.hit(x, y) {
                Some((frame, true)) if o.open.get() && frame.kind.resizable => {
                    let (left, top) = o.corner(&frame, x, y);
                    Some(if left == top { "nwse-resize" } else { "nesw-resize" })
                }
                _ => None,
            };
            o.canvas.set_cursor_from_name(cursor);
        });
        self.canvas.add_controller(motion);

        // The input region follows the widgets once they are laid out.
        let weak = self.me.clone();
        self.window.connect_realize(move |window| {
            let Some(clock) = window.frame_clock() else { return };
            let weak = weak.clone();
            clock.connect_after_paint(move |_| {
                if let Some(o) = weak.upgrade()
                    && o.region_dirty.replace(false)
                {
                    o.update_region();
                }
            });
        });
        let weak = self.me.clone();
        self.window.connect_map(move |_| {
            if let Some(o) = weak.upgrade() {
                o.region.replace(None);
                o.region_dirty.set(true);
            }
        });
    }

    // ---- open, close, sync --------------------------------------------------------

    fn set_open(&self, open: bool) {
        if self.open.replace(open) == open {
            return;
        }
        if let Some(id) = self.fade_timer.take() {
            id.remove();
        }
        self.fading.set(false);
        if open {
            self.shell.close_all_panels();
            if !self.window.is_visible()
                && let Some(monitor) = self.shell.focused_monitor()
            {
                self.window.set_monitor(Some(&monitor));
            }
            self.tick_clock();
            if let Some(refresh) = self.battery_refresh.borrow().as_ref() {
                refresh();
            }
            // Schedule aligned to the next minute boundary (0 wakeups in between).
            self.schedule_clock();
            let was_visible = self.window.is_visible();
            self.sync();
            if was_visible || !crate::anim::motion().enabled {
                self.root.add_css_class("open");
            } else {
                // A class set before the first frame would not animate.
                let first = Cell::new(true);
                let weak = self.me.clone();
                self.root.add_tick_callback(move |root, _| {
                    if !weak.upgrade().is_some_and(|o| o.open.get()) {
                        return glib::ControlFlow::Break;
                    }
                    if first.replace(false) {
                        return glib::ControlFlow::Continue;
                    }
                    if root.root().is_some() {
                        root.add_css_class("open");
                    }
                    glib::ControlFlow::Break
                });
            }
        } else {
            if let Some(id) = self.clock_timer.take() {
                id.remove();
            }
            self.closed.emit(&());
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
            self.root.remove_css_class("open");
            if !crate::anim::motion().enabled {
                self.sync();
                return;
            }
            self.fading.set(true);
            let weak = self.me.clone();
            self.fade_timer.replace(Some(glib::timeout_add_local_once(FADE, move || {
                if let Some(o) = weak.upgrade() {
                    o.fade_timer.take();
                    o.fading.set(false);
                    o.sync();
                }
            })));
            self.sync();
        }
    }

    fn tick_clock(&self) {
        let s = chrono::Local::now().format("%H:%M").to_string();
        if self.clock.label() != s {
            self.clock.set_label(&s);
        }
    }

    fn schedule_clock(&self) {
        if let Some(id) = self.clock_timer.take() {
            id.remove();
        }
        let now = chrono::Local::now();
        let wait_ms = ((60 - u64::from(now.second().min(59))) * 1000)
            .saturating_sub(u64::from(now.timestamp_subsec_millis()))
            .max(100);
        let weak = self.me.clone();
        self.clock_timer.replace(Some(glib::timeout_add_local_once(
            Duration::from_millis(wait_ms),
            move || {
                if let Some(o) = weak.upgrade()
                    && o.open.get()
                {
                    o.tick_clock();
                    o.schedule_clock();
                }
            },
        )));
    }

    /// Clicks pass through a pinned widget unless it was made clickable.
    fn clickthrough(&self, kind: &Kind) -> bool {
        !kind.clickable || self.state.borrow().place(kind.id).clickthrough
    }

    /// Shows what the state and the open flag call for.
    fn sync(&self) {
        let open = self.open.get();
        let mut any = false;
        let mut clickable = false;
        for kind in &KINDS {
            let (on, place) = {
                let state = self.state.borrow();
                (state.is_open(kind.id), state.place(kind.id))
            };
            let shown = on && (open || place.pinned);
            let visible = on && (open || self.fading.get() || place.pinned);
            let frame = if visible {
                Some(self.frame(kind.id))
            } else {
                // Free closed/unpinned widget trees once the fade completes.
                if let Some(old) = self.frames.borrow_mut().remove(kind.id) {
                    self.canvas.remove(&old.outer);
                }
                None
            };
            let Some(frame) = frame else { continue };
            let restore = visible && !frame.outer.is_visible();
            frame.outer.set_visible(visible);
            if restore { self.fit(&frame); }
            set_class(&frame.outer, "pinned", place.pinned);
            set_class(&frame.pin, "on", place.pinned);
            frame.click.set_visible(place.pinned && kind.clickable);
            set_class(&frame.click, "on", !place.clickthrough);
            let through = self.clickthrough(kind);
            let dim = !open && place.pinned && through && kind.id != "crosshair";
            frame.outer.set_opacity(if dim { self.cfg.borrow().clickthrough_opacity.clamp(0.0, 1.0) } else { 1.0 });
            any |= shown;
            clickable |= shown && !open && !through;
        }
        for (id, button) in self.toggles.borrow().iter() {
            set_class(button, "on", self.state.borrow().is_open(id));
        }
        self.taskbar.set_can_target(open);
        self.window.set_keyboard_mode(if open {
            KeyboardMode::Exclusive
        } else if clickable {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        });
        self.region_dirty.set(true);
        if open || any || self.fading.get() {
            if let Some(id) = self.release.take() {
                id.remove();
            }
            if !self.window.is_visible() {
                self.window.present();
            }
            self.window.queue_draw();
        } else {
            self.window.set_visible(false);
            if self.release.borrow().is_none() {
                let weak = self.me.clone();
                let id = glib::timeout_add_local_once(Duration::from_millis(550), move || {
                    if let Some(o) = weak.upgrade() {
                        o.release.take();
                        if !o.window.is_visible() {
                            WidgetExt::unrealize(&o.window);
                            util::trim_heap();
                        }
                    }
                });
                self.release.replace(Some(id));
            }
        }
    }

    /// While closed only the content of clickable pinned widgets takes input.
    fn update_region(&self) {
        let Some(surface) = self.window.surface() else { return };
        let rects = (!self.open.get()).then(|| {
            let frames = self.frames.borrow();
            KINDS
                .iter()
                .filter(|k| !self.clickthrough(k))
                .filter_map(|k| frames.get(k.id))
                .filter(|f| f.outer.is_visible() && f.outer.has_css_class("pinned"))
                .filter_map(|f| f.content_box.compute_bounds(&self.window))
                .map(|b| {
                    let (x, y) = (b.x().floor() as i32, b.y().floor() as i32);
                    [x, y, (b.x() + b.width()).ceil() as i32 - x, (b.y() + b.height()).ceil() as i32 - y]
                })
                .collect::<Vec<_>>()
        });
        if self.region.borrow().as_ref() == Some(&rects) {
            return;
        }
        match &rects {
            None => surface.set_input_region(None),
            Some(rects) => {
                let region = cairo::Region::create();
                for [x, y, w, h] in rects {
                    let _ = region.union_rectangle(&cairo::RectangleInt::new(*x, *y, *w, *h));
                }
                surface.set_input_region(Some(&region));
            }
        }
        self.region.replace(Some(rects));
        // The region goes out with the next commit.
        self.window.queue_draw();
    }

    // ---- widgets ------------------------------------------------------------------

    fn toggle_widget(&self, id: &'static str) {
        let on = {
            let mut state = self.state.borrow_mut();
            let on = !state.is_open(id);
            state.open.retain(|o| o != id);
            if on {
                state.open.push(id.to_owned());
            }
            state.save();
            on
        };
        self.sync();
        if on {
            self.raise(&self.frame(id));
        }
    }

    fn edit_place(&self, id: &str, f: impl FnOnce(&mut state::Place)) {
        {
            let mut state = self.state.borrow_mut();
            f(state.place_mut(id));
            state.save();
        }
        self.sync();
    }

    fn raise(&self, frame: &Frame) {
        frame.outer.insert_before(&self.canvas, None::<&gtk::Widget>);
    }

    /// The frame of a widget, built on first use.
    fn frame(&self, id: &'static str) -> Rc<Frame> {
        if let Some(frame) = self.frames.borrow().get(id) {
            return frame.clone();
        }
        let kind = kind(id).expect("overlay widget kind");
        let frame = Rc::new(Frame::new(kind, self.content(id)));
        let place = self.state.borrow().place(id);
        // Icon ligatures have the wrong width until the window's font
        // variables apply. Attach before measuring the minimum size.
        self.canvas.put(&frame.outer, place.x - MARGIN, place.y - MARGIN);
        let weak = self.me.clone();
        frame.center.connect_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.center(id);
            }
        });
        let weak = self.me.clone();
        frame.pin.connect_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.edit_place(id, |p| p.pinned = !p.pinned);
            }
        });
        let weak = self.me.clone();
        frame.click.connect_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.edit_place(id, |p| p.clickthrough = !p.clickthrough);
            }
        });
        let weak = self.me.clone();
        frame.close.connect_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.toggle_widget(id);
            }
        });
        // Widgets with no saved place start in the middle of the screen.
        let fresh = {
            let mut fresh = self.fresh.borrow_mut();
            let had = fresh.iter().any(|f| f == id);
            fresh.retain(|f| f != id);
            had && kind.center_button && id == "crosshair"
        };
        if fresh {
            let weak = self.me.clone();
            frame.outer.add_tick_callback(move |outer, _| {
                if outer.width() == 0 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(o) = weak.upgrade() {
                    o.center(id);
                }
                glib::ControlFlow::Break
            });
        }
        self.frames.borrow_mut().insert(id, frame.clone());
        self.fit(&frame);
        frame
    }

    fn content(&self, id: &'static str) -> gtk::Widget {
        match id {
            "crosshair" => crosshair::build(),
            "fpsLimiter" => fps::build(),
            "floatingImage" => {
                let weak = self.me.clone();
                let save_debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
                image::build(&self.cfg.borrow().floating_image.clone(), self.state.borrow().image_scale, move |scale| {
                    if let Some(o) = weak.upgrade() {
                        o.state.borrow_mut().image_scale = scale;
                        if let Some(id) = save_debounce.take() {
                            id.remove();
                        }
                        let w = weak.clone();
                        let slot = save_debounce.clone();
                        save_debounce.replace(Some(glib::timeout_add_local_once(
                            Duration::from_millis(300),
                            move || {
                                slot.take();
                                if let Some(o) = w.upgrade() {
                                    o.state.borrow().save();
                                }
                            },
                        )));
                    }
                })
            }
            "recorder" => {
                let weak = self.me.clone();
                recorder::build(Rc::new(move || {
                    if let Some(o) = weak.upgrade() {
                        o.set_open(false);
                    }
                }))
            }
            "resources" => match self.shell.get::<Stats>() {
                Some(stats) => {
                    let pages = (0..resources::TABS.len()).map(|tab| resources::page(&stats, tab)).collect();
                    self.tabbed(&resources::TABS, pages, |s| &mut s.resources_tab)
                }
                None => hint(t!("No load data")),
            },
            "notes" => notes::build(&self.closed),
            "volumeMixer" => match self.shell.get::<Audio>() {
                Some(audio) => {
                    let pages = vec![audio::overlay_page(&audio, false), audio::overlay_page(&audio, true)];
                    self.tabbed(&[("media_output", t!("Output")), ("mic", t!("Input"))], pages, |s| &mut s.mixer_tab)
                }
                None => hint(t!("No connection to the audio server")),
            },
            _ => hint(id),
        }
    }

    /// Pages under a row of tabs; the chosen tab is remembered in `slot`.
    fn tabbed(&self, tabs: &[(&str, &str)], pages: Vec<gtk::Widget>, slot: fn(&mut State) -> &mut u32) -> gtk::Widget {
        let stack = gtk::Stack::builder()
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .transition_duration(185)
            .build();
        let bar = gtk::Box::builder().homogeneous(true).css_classes(["overlay-tabs"]).build();
        let buttons: Rc<RefCell<Vec<gtk::Button>>> = Rc::default();
        for (i, ((icon, label), page)) in tabs.iter().zip(pages).enumerate() {
            stack.add_named(&page, Some(&i.to_string()));
            let content = gtk::Box::builder().halign(gtk::Align::Center).build();
            if !icon.is_empty() {
                content.append(&util::icon(icon));
            }
            content.append(&gtk::Label::new(Some(label)));
            let button = gtk::Button::builder().child(&content).focus_on_click(false).css_classes(["overlay-tab"]).build();
            let (stack, buttons_, weak) = (stack.clone(), buttons.clone(), self.me.clone());
            button.connect_clicked(move |_| {
                select(&stack, &buttons_.borrow(), i);
                if let Some(o) = weak.upgrade() {
                    let mut state = o.state.borrow_mut();
                    *slot(&mut state) = i as u32;
                    state.save();
                }
            });
            bar.append(&button);
            buttons.borrow_mut().push(button);
        }
        let current = (*slot(&mut self.state.borrow_mut()) as usize).min(tabs.len().saturating_sub(1));
        select(&stack, &buttons.borrow(), current);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["overlay-tabbed"]).build();
        root.append(&bar);
        root.append(&stack);
        root.upcast()
    }

    /// The size of the output the overlay is on; the canvas has it once configured.
    fn screen(&self) -> (f64, f64) {
        let monitor = self
            .window
            .surface()
            .and_then(|s| s.display().monitor_at_surface(&s))
            .or_else(|| self.shell.focused_monitor());
        match monitor {
            Some(m) => (m.geometry().width() as f64, m.geometry().height() as f64),
            None => (self.canvas.width() as f64, self.canvas.height() as f64),
        }
    }

    /// Keeps a widget on screen (places saved on a wider output would not be).
    fn fit(&self, frame: &Frame) {
        let (sw, sh) = self.screen();
        if sw <= 0.0 || sh <= 0.0 {
            return;
        }
        let p = self.state.borrow().on_screen(frame.kind.id, sw, sh);
        frame.set_size(p.width.min((sw - 62.).max(1.)), p.height.min((sh - 92.).max(1.)));
        let (_, w, _, _) = frame.outer.measure(gtk::Orientation::Horizontal, -1);
        let (_, h, _, _) = frame.outer.measure(gtk::Orientation::Vertical, w);
        let (cw, ch) = (w as f64 - 2.0 * MARGIN, h as f64 - 2.0 * MARGIN);
        let x = p.x.min(sw - cw).max(0.0).round();
        let y = p.y.min(sh - ch).max(0.0).round();
        self.canvas.move_(&frame.outer, x - MARGIN, y - MARGIN);
    }

    /// Puts the middle of a widget's content in the middle of the screen.
    fn center(&self, id: &'static str) {
        let Some(frame) = self.frames.borrow().get(id).cloned() else { return };
        let Some(bounds) = frame.content_box.compute_bounds(&self.canvas) else { return };
        let (sw, sh) = self.screen();
        let (cx, cy) = (sw / 2.0, sh / 2.0);
        let (dx, dy) = (cx - (bounds.x() + bounds.width() / 2.0) as f64, cy - (bounds.y() + bounds.height() / 2.0) as f64);
        let place = {
            let mut state = self.state.borrow_mut();
            let p = state.place_mut(id);
            let (x, y) = self.canvas.child_position(&frame.outer);
            p.x = (x + MARGIN + dx).round();
            p.y = (y + MARGIN + dy).round();
            let p = *p;
            state.save();
            p
        };
        self.canvas.move_(&frame.outer, place.x - MARGIN, place.y - MARGIN);
        self.region_dirty.set(true);
    }

    // ---- dragging -----------------------------------------------------------------

    /// The frame under a point, and whether the point is on its resize margin.
    fn hit(&self, x: f64, y: f64) -> Option<(Rc<Frame>, bool)> {
        let picked = self.canvas.pick(x, y, gtk::PickFlags::DEFAULT)?;
        let mut widget = picked.clone();
        while widget.parent().as_ref() != Some(self.canvas.upcast_ref()) {
            widget = widget.parent()?;
        }
        let frame = self.frames.borrow().values().find(|f| f.outer.upcast_ref::<gtk::Widget>() == &widget).cloned()?;
        let margin = picked == widget;
        Some((frame, margin))
    }

    /// Which corner a resize from this point drags.
    fn corner(&self, frame: &Frame, x: f64, y: f64) -> (bool, bool) {
        let Some(b) = frame.outer.compute_bounds(&self.canvas) else { return (false, false) };
        ((x as f32) < b.x() + b.width() / 2.0, (y as f32) < b.y() + b.height() / 2.0)
    }

    fn begin_drag(&self, x: f64, y: f64) -> bool {
        let open = self.open.get();
        let (mode, id) = match self.hit(x, y) {
            None if open => (DragMode::Dismiss, ""),
            Some((frame, margin)) if open => {
                self.raise(&frame);
                let mode = if margin && frame.kind.resizable {
                    let (left, top) = self.corner(&frame, x, y);
                    DragMode::Resize { left, top }
                } else {
                    DragMode::Move
                };
                (mode, frame.kind.id)
            }
            _ => return false,
        };
        let mut start = self.state.borrow().place(id);
        if let Some(frame) = self.frames.borrow().get(id) {
            let (x, y) = self.canvas.child_position(&frame.outer);
            (start.x, start.y) = (x + MARGIN, y + MARGIN);
            if frame.kind.resizable {
                (start.width, start.height) = frame.content_size();
            }
        }
        self.drag.replace(Some(Drag { mode, id, start, moved: false }));
        true
    }

    fn update_drag(&self, dx: f64, dy: f64) {
        let mut drag = self.drag.borrow_mut();
        let Some(drag) = drag.as_mut() else { return };
        drag.moved |= dx.hypot(dy) >= CLICK_SLOP;
        let Some(frame) = self.frames.borrow().get(drag.id).cloned() else { return };
        let s = drag.start;
        let (x, y, w, h) = match drag.mode {
            DragMode::Dismiss => return,
            DragMode::Move => {
                let (cw, ch) = (frame.outer.width() as f64 - 2.0 * MARGIN, frame.outer.height() as f64 - 2.0 * MARGIN);
                let (sw, sh) = self.screen();
                let x = (s.x + dx).clamp(0.0, (sw - cw).max(0.0));
                let y = (s.y + dy).clamp(0.0, (sh - ch).max(0.0));
                (x, y, s.width, s.height)
            }
            DragMode::Resize { left, top } => {
                let want_w = s.width + if left { -dx } else { dx };
                let want_h = s.height + if top { -dy } else { dy };
                let (w, h) = frame.set_size(want_w, want_h);
                let x = if left { s.x + s.width - w } else { s.x };
                let y = if top { s.y + s.height - h } else { s.y };
                (x.max(0.0), y.max(0.0), w, h)
            }
        };
        self.canvas.move_(&frame.outer, x - MARGIN, y - MARGIN);
        self.region_dirty.set(true);
        let mut state = self.state.borrow_mut();
        let p = state.place_mut(drag.id);
        (p.x, p.y) = (x.round(), y.round());
        if matches!(drag.mode, DragMode::Resize { .. }) {
            (p.width, p.height) = (w, h);
        }
    }

    fn end_drag(&self) {
        let Some(drag) = self.drag.take() else { return };
        match drag.mode {
            DragMode::Dismiss if !drag.moved => self.set_open(false),
            DragMode::Dismiss => {}
            _ => self.state.borrow().save(),
        }
    }
}

fn select(stack: &gtk::Stack, buttons: &[gtk::Button], i: usize) {
    stack.set_visible_child_name(&i.to_string());
    for (n, b) in buttons.iter().enumerate() {
        set_class(b, "on", n == i);
    }
}

fn hint(text: &str) -> gtk::Widget {
    gtk::Label::builder().label(text).css_classes(["dim"]).build().upcast()
}

#[test]
fn toolbar_avoids_saved_cards_without_moving_them() {
    let centered = toolbar(2560, 1080, 430, 56, &[]);
    assert_eq!((centered.x(), centered.y()), (1065, 64));
    let recorder = gdk::Rectangle::new(110, 49, 1090, 205);
    let shifted = toolbar(2560, 1080, 430, 56, &[recorder]);
    assert!(shifted.intersect(&recorder).is_none());
    assert_eq!(shifted.y(), 64);
    let below = toolbar(1280, 720, 430, 56, &[recorder]);
    assert!(below.intersect(&recorder).is_none());
    assert!(below.y() > recorder.y() + recorder.height());
}
