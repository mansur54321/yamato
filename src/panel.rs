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
    BottomCenter,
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
            Placement::BottomCenter => &[Edge::Bottom],
            Placement::Left => &[Edge::Top, Edge::Bottom, Edge::Left],
            Placement::Right => &[Edge::Top, Edge::Bottom, Edge::Right],
        }
    }
}

struct Inner {
    window: gtk::Window,
    placement: Placement,
    /// Where on the bar the panel was asked for, px from the monitor's left edge:
    /// a top panel opens centred under that point, not in its corner.
    under: Cell<Option<f64>>,
    /// The window is off its corner, under such a point.
    moved: Cell<bool>,
    reveal: RevealBin,
    anim: Anim,
    open: Cell<bool>,
    stale_focus_out: Cell<bool>,
    /// A drag from the panel is running: it takes the keyboard focus, and that
    /// focus-out must not close the panel.
    held: Cell<bool>,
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
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["panel-card", name])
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
        window.set_resizable(false);
        window.init_layer_shell();
        window.set_namespace(Some(&format!("yamato-{name}")));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        for &edge in placement.anchors() {
            window.set_anchor(edge, true);
        }

        let panel = Panel(Rc::new(Inner {
            anim: Anim::new(&reveal_bin, 0.0, Motion::Panel),
            window,
            placement,
            under: Cell::new(None),
            moved: Cell::new(false),
            reveal: reveal_bin,
            open: Cell::new(false),
            stale_focus_out: Cell::new(false),
            held: Cell::new(false),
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
            } else if inner.held.get() {
                log::debug!("panel: focus-out during a drag, kept open");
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
            self.0.held.set(true);
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let Some(inner) = weak.upgrade() else { return };
            inner.held.set(false);
            if inner.open.get() {
                arm_grab(&inner);
            }
            if inner.open.get() && !inner.window.is_active() {
                // A layer surface can't ask for focus; exclusive mode for a moment
                // hands it the keyboard back.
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
    /// ends, which takes a fresh grab and the focus back. Bounded, in case `other`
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

    /// Opens a top panel centred under `x` (px from the monitor's left edge, where
    /// its bar module is) and kept on screen; `None` leaves it in its corner.
    pub fn set_under(&self, x: Option<f64>) {
        self.0.under.set(x);
    }

    pub fn window(&self) -> &gtk::Window {
        &self.0.window
    }

    pub fn is_open(&self) -> bool {
        self.0.open.get()
    }

    pub fn open(&self, monitor: Option<&gdk::Monitor>) {
        let inner = &self.0;
        if inner.open.replace(true) {
            return;
        }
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
            inner.window.set_monitor(Some(monitor));
        }
        let top = matches!(inner.placement, Placement::TopLeft | Placement::TopCenter | Placement::TopRight);
        // Centred under the point, and anchored to the screen edge on the point's
        // side: a panel that turns out wider than it measures now (its content is
        // filled on open) grows towards the middle, not off the screen.
        let place = inner.under.get().zip(monitor).filter(|_| top).map(|(x, monitor)| {
            let screen = monitor.geometry().width();
            let half = f64::from(inner.window.measure(gtk::Orientation::Horizontal, -1).1) / 2.0;
            let left = x <= f64::from(screen) / 2.0;
            let gap = if left { x - half } else { f64::from(screen) - x - half };
            (left, (gap.round() as i32).max(0))
        });
        // Only a panel this has moved goes back to its corner: some place themselves.
        if place.is_some() || inner.moved.get() {
            let anchors = inner.placement.anchors();
            let (left, right) = match place {
                Some((left, _)) => (left, !left),
                None => (anchors.contains(&Edge::Left), anchors.contains(&Edge::Right)),
            };
            inner.window.set_anchor(Edge::Left, left);
            inner.window.set_anchor(Edge::Right, right);
            let gap = place.map_or(0, |(_, gap)| gap);
            inner.window.set_margin(Edge::Left, if left { gap } else { 0 });
            inner.window.set_margin(Edge::Right, if right { gap } else { 0 });
            inner.moved.set(place.is_some());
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
        let weak = Rc::downgrade(&self.0);
        inner.anim.animate_to_then(0.0, move || {
            if let Some(inner) = weak.upgrade()
                && !inner.open.get()
            {
                inner.window.set_visible(false);
            }
        });
        inner.closed.emit(&());
    }

    pub fn toggle(&self, monitor: Option<&gdk::Monitor>) {
        if self.is_open() { self.close() } else { self.open(monitor) }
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
}

/// (Re)takes the focus grab; it is cleared by a click outside, or inert after a drag.
fn arm_grab(inner: &Rc<Inner>) {
    let Some(app) = inner.window.application() else { return };
    let weak = Rc::downgrade(inner);
    let grab = focus_grab::grab(&app, move || {
        let Some(inner) = weak.upgrade() else { return };
        if inner.held.get() {
            log::debug!("panel: focus grab cleared during a drag, kept open");
        } else {
            log::debug!("panel: focus grab cleared, closing");
            Panel(inner).close();
        }
    });
    inner.grab.replace(grab);
}
