//! Spring-animated layer-shell panels: drawers under the bar and centred dialogs.
//! A panel window is sized to its card once; opening and closing only move the
//! card through a `RevealBin`; GTK derives the blur region from the card's
//! `backdrop-filter`, so it follows the animation frame by frame.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::focus_grab::{self, Grab};
use crate::util::Subscribers;
use crate::widgets::{Reveal, RevealBin};

#[derive(Clone, Copy, Debug)]
pub enum Placement {
    TopLeft,
    TopCenter,
    TopRight,
    Center,
    Full,
    /// Full height along the left edge (left sidebar).
    Left,
    /// Full height along the right edge (right sidebar).
    Right,
}

impl Placement {
    fn anchors(self) -> &'static [Edge] {
        match self {
            Placement::TopLeft => &[Edge::Top, Edge::Left],
            Placement::TopCenter => &[Edge::Top],
            Placement::TopRight => &[Edge::Top, Edge::Right],
            Placement::Center => &[],
            Placement::Full => &[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right],
            Placement::Left => &[Edge::Top, Edge::Bottom, Edge::Left],
            Placement::Right => &[Edge::Top, Edge::Bottom, Edge::Right],
        }
    }
}

struct Inner {
    window: gtk::Window,
    placement: Placement,
    /// Centre of the invoking module along the bar in logical pixels.
    under: Cell<Option<f64>>,
    mini: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    rail: Cell<bool>,
    mode: Reveal,
    /// The window is off its corner, under such a point.
    moved: Cell<bool>,
    reveal: RevealBin,
    anim: Anim,
    open: Cell<bool>,
    stale_focus_out: Cell<bool>,
    /// A menu, drag or outgoing sibling temporarily owns keyboard focus.
    holds: Cell<usize>,
    release: RefCell<Option<glib::SourceId>>,
    /// Hyprland's focus grab while open: a click outside the shell closes the panel.
    grab: RefCell<Option<Grab>>,
    opened: Subscribers<()>,
    closed: Subscribers<()>,
}

#[derive(Clone)]
pub struct Panel(Rc<Inner>);

impl Panel {
    /// `content` is placed in a `.panel-card.<name>` box; the window stays transparent
    /// around the card so styles can give it margins and a shadow.
    pub fn new(
        shell: &Shell,
        name: &str,
        placement: Placement,
        reveal: Reveal,
        content: &impl IsA<gtk::Widget>,
    ) -> Self {
        let full = matches!(placement, Placement::Full);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes([if full { "panel-stage" } else { "panel-card" }, name])
            .build();
        card.append(content);
        let reveal_bin = RevealBin::new(reveal, &card);
        reveal_bin.set_progress(0.0);
        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-panel"])
            .child(&reveal_bin)
            .build();
        // Not resizable, so the window also shrinks when its content does.
        window.set_resizable(full);
        window.init_layer_shell();
        if full { window.set_exclusive_zone(-1); }
        window.set_namespace(Some(&format!("yamato-{name}")));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        for &edge in placement.anchors() {
            window.set_anchor(edge, true);
        }

        let panel = Panel(Rc::new(Inner {
            anim: Anim::new(&reveal_bin, 0.0, Motion::Panel).with_epsilon(0.004),
            window,
            placement,
            under: Cell::new(None),
            mini: RefCell::default(),
            rail: Cell::new(false),
            mode: reveal,
            moved: Cell::new(false),
            reveal: reveal_bin,
            open: Cell::new(false),
            stale_focus_out: Cell::new(false),
            holds: Cell::new(0),
            release: RefCell::default(),
            grab: Default::default(),
            opened: Default::default(),
            closed: Default::default(),
        }));

        let weak = Rc::downgrade(&panel.0);
        panel.0.anim.connect_update(move |v| {
            if let Some(inner) = weak.upgrade() {
                inner.reveal.set_progress(v);
            }
        });
        // The opening animation starts once the surface is mapped and has a frame clock.
        let weak = Rc::downgrade(&panel.0);
        panel.0.reveal.connect_map(move |_| {
            if let Some(inner) = weak.upgrade()
                && inner.open.get()
            {
                if crate::anim::motion().highlight && inner.anim.value() == 0. && !inner.reveal.is_expanded() {
                    inner.anim.jump(0.08);
                    inner.anim.impulse(4.);
                }
                inner.anim.animate_to(1.0);
                arm_grab(&inner);
            }
        });

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&panel.0);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(inner) = weak.upgrade() {
                Panel(inner).close();
            }
            glib::Propagation::Stop
        });
        panel.0.window.add_controller(keys);

        // Once closing starts, keys no longer reach the content.
        let closing = gtk::EventControllerKey::new();
        closing.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&panel.0);
        closing.connect_key_pressed(move |_, _, _, _| match weak.upgrade() {
            Some(inner) if !inner.open.get() => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        panel.0.window.add_controller(closing);

        // A click, scroll or edit must see the current controls immediately.
        // Escape can simply reverse the spring at its current velocity.
        let interact = gtk::EventControllerLegacy::new();
        interact.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&panel.0);
        interact.connect_event(move |_, event| {
            let direct = match event.event_type() {
                gdk::EventType::ButtonPress | gdk::EventType::Scroll | gdk::EventType::TouchBegin => true,
                gdk::EventType::KeyPress => event.downcast_ref::<gdk::KeyEvent>()
                    .is_some_and(|e| e.keyval() != gdk::Key::Escape),
                _ => false,
            };
            if direct && let Some(inner) = weak.upgrade() && inner.open.get() && inner.anim.is_running() {
                inner.anim.jump(1.);
            }
            glib::Propagation::Proceed
        });
        panel.0.window.add_controller(interact);

        // A right click on an entry opens GTK's text menu: a popup, which takes the
        // keyboard and Hyprland's focus grab from the panel. The panel is held while
        // the menu is up; the hold's end takes the grab and the focus back.
        let menu = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(&panel.0);
        menu.connect_pressed(move |_, _, x, y| {
            let Some(inner) = weak.upgrade() else { return };
            let text = inner
                .window
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_then(|w| std::iter::successors(Some(w), |w| w.parent()).find(|w| w.is::<gtk::Text>()));
            let Some(text) = text else { return };
            let panel = Panel(inner);
            panel.hold(true);
            // The text makes the menu its child while it handles this press.
            glib::idle_add_local_once(move || {
                let popover = std::iter::successors(text.first_child(), |w| w.next_sibling())
                    .find_map(|w| w.downcast::<gtk::Popover>().ok())
                    .filter(|p| p.is_visible());
                let Some(popover) = popover else { return panel.hold(false) };
                // Dressed like the tray's menus, in every style.
                popover.add_css_class("tray-menu");
                let handler = Rc::new(RefCell::new(None::<glib::SignalHandlerId>));
                let slot = handler.clone();
                let id = popover.connect_closed(move |popover| {
                    if let Some(id) = slot.borrow_mut().take() {
                        popover.disconnect(id);
                        panel.hold(false);
                    }
                });
                handler.replace(Some(id));
            });
        });
        panel.0.window.add_controller(menu);

        // Keyboard focus moving elsewhere (a click on a window) closes the panel, unless
        // a focus grab is up: then only a click outside does. With Hyprland's
        // follow_mouse the focus leaves as soon as the pointer moves onto a window.
        let weak = Rc::downgrade(&panel.0);
        panel.0.window.connect_is_active_notify(move |window| {
            if window.is_active() {
                return;
            }
            let Some(inner) = weak.upgrade() else { return };
            if inner.grab.borrow().is_some() {
                log::debug!("panel: focus-out under a focus grab, kept open");
            } else if inner.holds.get() > 0 {
                log::debug!("panel: focus-out while held, kept open");
            } else if inner.stale_focus_out.replace(false) {
                log::debug!("panel: focus-out from before the reopen, kept open");
            } else {
                log::debug!("panel: focus-out, closing");
                Panel(inner).close();
            }
        });
        panel
    }

    /// Keeps the panel open through the focus-out of a drag that starts in it; after
    /// the drop the panel takes the focus back. The focus-out can come just after the
    /// drag ends, so the hold lasts a little longer.
    pub fn hold(&self, on: bool) {
        if on {
            self.0.holds.set(self.0.holds.get() + 1);
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let Some(inner) = weak.upgrade() else { return };
            // More than one popup or outgoing panel can hold this one.
            let count = inner.holds.get();
            inner.holds.set(count.saturating_sub(1));
            if count != 1 { return; }
            // Replacing a still-valid grab deactivates the incoming panel
            // on Hyprland, typically just after the exit animation ends.
            if inner.open.get() && (!inner.window.is_active() || inner.grab.borrow().is_none()) {
                arm_grab(&inner);
            }
            if inner.open.get() && inner.grab.borrow().is_none() && !inner.window.is_active() {
                // Hyprland's grab already returns the keyboard to this panel.
                // Asking for exclusive focus can cancel that new grab.
                let window = inner.window.clone();
                window.set_keyboard_mode(KeyboardMode::Exclusive);
                glib::timeout_add_local_once(Duration::from_millis(250), move || {
                    window.set_keyboard_mode(KeyboardMode::OnDemand)
                });
            }
        });
    }

    /// Holds this panel open while `other` finishes closing. On Hyprland the unmap of
    /// a surface under the pointer hands the keyboard to the window below, and the
    /// grab taken while `other` was still mapped lists it; once it is gone the hold
    /// ends and we restore the grab if needed. Bounded, in case `other`
    /// opens again and never hides.
    pub fn hold_while_closing(&self, other: &Panel) {
        let window = other.window().clone();
        if !window.is_visible() {
            return;
        }
        self.hold(true);
        let handler = Rc::new(RefCell::new(None::<glib::SignalHandlerId>));
        let (this, slot) = (self.clone(), handler.clone());
        let id = window.connect_visible_notify(move |w| {
            if w.is_visible() {
                return;
            }
            if let Some(id) = slot.borrow_mut().take() {
                w.disconnect(id);
                this.hold(false);
            }
        });
        handler.replace(Some(id));
        let this = self.clone();
        glib::timeout_add_local_once(Duration::from_secs(2), move || {
            if let Some(id) = handler.borrow_mut().take() {
                window.disconnect(id);
                this.hold(false);
            }
        });
    }

    pub fn set_under(&self, position: Option<f64>, rail: bool) {
        self.0.under.set(position);
        self.0.rail.set(rail);
    }

    /// The app menu can switch to the workspace grid while already mapped.
    pub fn center_top(&self) {
        let inner = &self.0;
        if !inner.moved.replace(false) { return; }
        inner.under.set(None);
        inner.reveal.set_origin(None);
        inner.reveal.set_mode(Reveal::Down);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            inner.window.set_anchor(edge, edge == Edge::Top);
            inner.window.set_margin(edge, 0);
        }
    }

    pub fn window(&self) -> &gtk::Window {
        &self.0.window
    }

    pub fn expand_from(&self, card: &gtk::Widget) {
        self.0.mini.replace(Some(card.downgrade()));
    }

    pub fn is_open(&self) -> bool {
        self.0.open.get()
    }

    pub fn open(&self, monitor: Option<&gdk::Monitor>) {
        let inner = &self.0;
        if inner.open.replace(true) {
            return;
        }
        if let Some(id) = inner.release.take() {
            id.remove();
            // A quick reopen before the tooltip grace period ends also needs
            // a fresh frame clock. present() recreates the surface in this turn.
            if !inner.window.is_visible() {
                WidgetExt::unrealize(&inner.window);
            }
        }
        inner.anim.set_motion(Motion::Panel);
        inner.reveal.set_can_target(true);
        // Always map it again: niri gives an on-demand surface keyboard focus only when
        // it maps, and a bar press that reopens a closing panel also takes the focus
        // away. A closing window that still has focus gets one more focus-out (from that
        // press or from the unmap), and it must not close the reopened panel.
        let closing = inner.window.is_visible();
        inner.stale_focus_out.set(closing && inner.window.is_active());
        if closing {
            // The card turns back from where it is.
            inner.window.set_visible(false);
        } else {
            inner.anim.jump(0.0);
        }
        if let Some(monitor) = monitor {
            if monitor.geometry().height() < 850 {
                inner.window.add_css_class("short-output");
            } else {
                inner.window.remove_css_class("short-output");
            }
            inner.window.set_monitor(Some(monitor));
        }
        let top = matches!(inner.placement, Placement::TopLeft | Placement::TopCenter | Placement::TopRight);
        let rail = inner.rail.get();
        let sidebar = matches!(inner.placement, Placement::Right);
        let (start, end, orientation) = if rail {
            (Edge::Top, Edge::Bottom, gtk::Orientation::Vertical)
        } else {
            (Edge::Left, Edge::Right, gtk::Orientation::Horizontal)
        };
        // Anchor to the closer edge so dynamically populated panels grow inward.
        let place = inner.under.get().zip(monitor).filter(|_| top).map(|(at, monitor)| {
            let g = monitor.geometry();
            let screen = f64::from(if rail { g.height() } else { g.width() });
            let half = f64::from(inner.window.measure(orientation, -1).1) / 2.0;
            let first = at <= screen / 2.0;
            let gap = if first { at - half } else { screen - at - half };
            (first, (gap.round() as i32).max(0))
        });
        let sideways = rail && (place.is_some() || sidebar);
        let origin = inner.under.get().zip(monitor).filter(|_| top || (!rail && sidebar)).map(|(at, m)| {
            let (first, gap) = place.unwrap_or((false, 0));
            let len = if rail { m.geometry().height() } else { m.geometry().width() };
            let inset = if first { at } else { f64::from(len) - at };
            (first, (inset - f64::from(gap)) as f32)
        });
        inner.reveal.set_origin(origin);
        inner.reveal.set_mode(if sideways { Reveal::Left } else { inner.mode });
        if place.is_some() || sideways || inner.moved.get() {
            let defaults = if sideways { Placement::Left } else { inner.placement }.anchors();
            for edge in [Edge::Left, Edge::Top, Edge::Bottom, Edge::Right] {
                let (anchored, margin) = match place {
                    Some((first, gap)) if edge == start || edge == end => {
                        let on = first == (edge == start);
                        (on, if on { gap } else { 0 })
                    }
                    _ => (defaults.contains(&edge), 0),
                };
                inner.window.set_anchor(edge, anchored);
                inner.window.set_margin(edge, margin);
            }
            inner.moved.set(place.is_some() || sideways);
        }
        inner.reveal.collapse();
        if inner.window.namespace().as_deref() == Some("yamato-media") {
            inner.window.set_exclusive_zone(0);
        }
        if let Some(card) = inner.mini.take().and_then(|c| c.upgrade())
            && crate::anim::motion().glass
            && let Some(desk) = card.root().and_downcast::<gtk::Window>()
            && desk.has_css_class("yamato-desktop")
            && let Some(bounds) = card.compute_bounds(&desk)
            && let Some(monitor) = monitor
        {
            let size = monitor.geometry();
            let x = desk.margin(Edge::Left) + bounds.x().round() as i32;
            let desk_y = if desk.is_anchor(Edge::Top) {
                desk.margin(Edge::Top)
            } else {
                (size.height() - desk.height()) / 2
            };
            let y = desk_y + bounds.y().round() as i32;
            let left = (x - 10).clamp(0, (size.width() - 640).max(0));
            let top = (y - 10).clamp(0, (size.height() - 315).max(0));
            for (edge, on, margin) in [(Edge::Top, true, top), (Edge::Left, true, left),
                (Edge::Right, false, 0), (Edge::Bottom, false, 0)] {
                inner.window.set_anchor(edge, on);
                inner.window.set_margin(edge, margin);
            }
            inner.window.set_exclusive_zone(-1);
            inner.moved.set(true);
            inner.reveal.set_origin(None);
            inner.reveal.expand(&card, (x - left) as f32, (y - top) as f32);
            inner.anim.set_motion(Motion::Calm);
        }
        inner.window.present();
        inner.opened.emit(&());
    }

    pub fn close(&self) {
        let inner = &self.0;
        if !inner.open.replace(false) {
            return;
        }
        inner.reveal.set_can_target(false);
        inner.grab.replace(None);
        inner.anim.set_motion(if inner.reveal.is_expanded() { Motion::Panel } else { Motion::Quick });
        let weak = Rc::downgrade(&self.0);
        inner.anim.animate_to_then(0.0, move || {
            // A tick runs in the frame clock's update phase. Unmapping there
            // can leave a PREPARING frame on the surface when it maps again.
            glib::idle_add_local_once(move || {
                if let Some(inner) = weak.upgrade()
                    && !inner.open.get() && !inner.anim.is_running()
                {
                    inner.window.set_visible(false);
                    inner.reveal.collapse();
                    // GTK may still query the pointer for a pending tooltip.
                    // Keep the surface through that grace period, then free
                    // its buffers. An immediate reopen cancels the release.
                    let id = glib::timeout_add_local_once(Duration::from_millis(550), move || {
                        if let Some(inner) = weak.upgrade() {
                            inner.release.take();
                            if !inner.window.is_visible() {
                                WidgetExt::unrealize(&inner.window);
                                crate::util::trim_heap();
                            }
                        }
                    });
                    inner.release.replace(Some(id));
                }
            });
        });
        inner.closed.emit(&());
    }

    /// A second glass surface may spend several frames building its first
    /// texture. Unmap the previous one before that work can stall its exit.
    pub(crate) fn finish_exit(&self) {
        let inner = &self.0;
        if !inner.open.get() && inner.window.is_visible() {
            inner.anim.jump(0.);
            inner.window.set_visible(false);
            inner.reveal.collapse();
            if inner.release.borrow().is_none() {
                let weak = Rc::downgrade(inner);
                let id = glib::timeout_add_local_once(Duration::from_millis(550), move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.release.take();
                        if !inner.window.is_visible() {
                            WidgetExt::unrealize(&inner.window);
                            crate::util::trim_heap();
                        }
                    }
                });
                inner.release.replace(Some(id));
            }
        }
    }

    /// Runs when the panel starts opening (refresh data, focus an entry…).
    pub fn connect_opened(&self, f: impl Fn() + 'static) {
        self.0.opened.add(move |_| {
            f();
            glib::ControlFlow::Continue
        });
    }

    pub fn connect_closed(&self, f: impl Fn() + 'static) {
        self.0.closed.add(move |_| {
            f();
            glib::ControlFlow::Continue
        });
    }

    /// Release visible content only after the last frame of the exit transition.
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        self.0.window.connect_visible_notify(move |window| {
            if !window.is_visible() { f(); }
        });
    }
}

/// (Re)takes the focus grab; it is cleared by a click outside, or inert after a drag.
fn arm_grab(inner: &Rc<Inner>) {
    inner.grab.take();
    let weak = Rc::downgrade(inner);
    let grab = focus_grab::grab(&inner.window, move || {
        let Some(inner) = weak.upgrade() else { return };
        if inner.holds.get() > 0 {
            inner.grab.take();
            log::debug!("panel: focus grab cleared while held, kept open");
        } else {
            log::debug!("panel: focus grab cleared, closing");
            Panel(inner).close();
        }
    });
    inner.grab.replace(grab);
}
