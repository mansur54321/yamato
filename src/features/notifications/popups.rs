//! Popup cards in the top-right corner of the focused output: one layer-shell
//! window, newest card on top, at most four. Cards spring in sideways and the
//! others close gaps through transforms only; the window takes input only on cards.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::Local;
use gtk::{cairo, gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::MinuteTicker;
use super::card::{Card, Kind};
use super::service::{Event, Notification, Notifications, Reason};
use crate::anim::{Anim, Motion};
use crate::app::Shell;

/// A fifth card pushes the oldest non-critical one out; it stays in the history.
const MAX_CARDS: usize = 4;
/// After the pointer leaves a card it stays at least this long.
const MIN_RESUME: Duration = Duration::from_secs(1);
/// Slide distance in card widths; past 1 a card is off the output.
const OFF: f64 = 1.1;
/// Transparent room left of the cards for the arrival spring's overshoot.
const SLACK: i32 = 64;

mod imp {
    use super::*;

    pub struct Item {
        pub widget: gtk::Widget,
        /// Horizontal offset in card widths: 0 in place, `OFF` gone.
        pub x: Anim,
        /// Drawn top edge in pixels; springs towards `slot` when the stack shifts.
        pub y: Anim,
        pub slot: i32,
        pub placed: bool,
        pub leaving: bool,
    }

    #[derive(Default)]
    pub struct PopupStack {
        pub items: RefCell<Vec<Item>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PopupStack {
        const NAME: &'static str = "YamatoNotifStack";
        type Type = super::PopupStack;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("notif-stack");
        }
    }

    impl ObjectImpl for PopupStack {
        fn dispose(&self) {
            for item in self.items.take() {
                item.widget.unparent();
            }
        }
    }

    impl WidgetImpl for PopupStack {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let items = self.items.borrow();
            if orientation == gtk::Orientation::Horizontal {
                // Cards get their minimum width, so long text wraps instead of widening the window.
                let width = items.iter().map(|i| i.widget.measure(orientation, -1).0).max().unwrap_or(0) + SLACK;
                return (width, width, -1, -1);
            }
            let width = if for_size < 0 { -1 } else { (for_size - SLACK).max(0) };
            let height = items
                .iter()
                .filter(|i| !i.leaving)
                .map(|i| i.widget.measure(orientation, width).1)
                .sum();
            (0, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let card_width = (width - SLACK).max(0);
            {
                let mut items = self.items.borrow_mut();
                let mut top = 0;
                for item in items.iter_mut() {
                    let height = item.widget.measure(gtk::Orientation::Vertical, card_width).1;
                    // Leaving cards keep their slot; the others take the next free one and
                    // spring there from where they are drawn now.
                    if !item.leaving {
                        if !item.placed {
                            item.placed = true;
                            item.y.jump(f64::from(top));
                        } else if item.slot != top {
                            item.y.animate_to(f64::from(top));
                        }
                        item.slot = top;
                        top += height;
                    }
                    let at = graphene::Point::new(SLACK as f32, item.slot as f32);
                    item.widget.allocate(card_width, height, -1, Some(gsk::Transform::new().translate(&at)));
                }
            }
            self.obj().update_input_region();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let width = f64::from((obj.width() - SLACK).max(0));
            let items = self.items.borrow();
            // Leaving cards go underneath; of the others the newest is drawn last.
            let order = items.iter().filter(|i| i.leaving).chain(items.iter().rev().filter(|i| !i.leaving));
            for item in order {
                let x = item.x.value();
                let alpha = (1.0 - x).clamp(0.0, 1.0);
                if alpha <= 0.001 {
                    continue;
                }
                let dx = (x * width).max(-f64::from(SLACK));
                let dy = item.y.value() - f64::from(item.slot);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(dx as f32, dy as f32));
                if crate::anim::motion().glass && !item.leaving && item.x.target() <= 0.0 {
                    let stretch = (item.x.velocity().abs() / 95.).min(0.082) as f32;
                    let shrink = 0.13 * x.clamp(0., 1.) as f32;
                    let at = graphene::Point::new(obj.width() as f32 - 16., item.slot as f32 + 20.);
                    snapshot.translate(&at);
                    snapshot.scale(1. - shrink + stretch, 1. - shrink - stretch * 0.55);
                    snapshot.translate(&graphene::Point::new(-at.x(), -at.y()));
                }
                let fade = alpha < 0.999;
                if fade {
                    snapshot.push_opacity(alpha);
                }
                obj.snapshot_child(&item.widget, snapshot);
                if fade {
                    snapshot.pop();
                }
                snapshot.restore();
            }
        }

        fn map(&self) {
            self.parent_map();
            // Cards pushed while the window was hidden start sliding once it shows.
            for item in self.items.borrow().iter().filter(|i| !i.leaving && i.x.target() > 0.0) {
                item.x.animate_to(0.0);
            }
        }
    }
}

glib::wrapper! {
    /// Cards stacked from the top. Arrivals spring in from the right, leavers slide
    /// out, the rest move into the gap; frames only change transforms, never layout.
    pub struct PopupStack(ObjectSubclass<imp::PopupStack>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PopupStack {
    fn new() -> Self {
        glib::Object::new()
    }

    fn push_front(&self, widget: &impl IsA<gtk::Widget>) {
        let widget = widget.upcast_ref::<gtk::Widget>().clone();
        let x = Anim::new(self, OFF, Motion::Pop);
        let y = Anim::new(self, 0.0, Motion::Panel).with_epsilon(0.05);
        for anim in [&x, &y] {
            let stack = self.downgrade();
            anim.connect_update(move |_| {
                if let Some(stack) = stack.upgrade() {
                    stack.queue_draw();
                }
            });
        }
        widget.insert_before(self, self.first_child().as_ref());
        let item = imp::Item { widget, x: x.clone(), y, slot: 0, placed: false, leaving: false };
        self.imp().items.borrow_mut().insert(0, item);
        self.queue_resize();
        if self.is_mapped() {
            x.animate_to(0.0);
        }
    }

    /// Sets an interactive horizontal swipe offset (fraction of card width, 0..1+).
    fn set_drag(&self, widget: &impl IsA<gtk::Widget>, x: f64) {
        let target = widget.upcast_ref::<gtk::Widget>();
        if let Some(item) = self.imp().items.borrow().iter().find(|i| !i.leaving && i.widget == *target) {
            item.x.jump(x.clamp(-0.08, 1.25));
        }
    }

    /// Ends a horizontal swipe: returns `true` when pulled past the dismiss threshold,
    /// otherwise springs the card smoothly back to 0.
    fn release_drag(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        let target = widget.upcast_ref::<gtk::Widget>();
        let items = self.imp().items.borrow();
        let Some(item) = items.iter().find(|i| !i.leaving && i.widget == *target) else {
            return false;
        };
        if item.x.value() >= 0.35 {
            true
        } else {
            item.x.animate_to(0.0);
            false
        }
    }

    /// Slides `widget` out and drops it; `done` runs once it is gone.
    fn remove(&self, widget: &impl IsA<gtk::Widget>, done: impl FnOnce() + 'static) {
        let widget = widget.upcast_ref::<gtk::Widget>();
        let x = {
            let mut items = self.imp().items.borrow_mut();
            let Some(item) = items.iter_mut().find(|i| i.widget == *widget && !i.leaving) else {
                return;
            };
            item.leaving = true;
            item.x.clone()
        };
        widget.set_can_target(false);
        self.queue_resize();
        x.set_motion(Motion::Panel);
        let (stack, widget) = (self.downgrade(), widget.clone());
        x.animate_to_then(OFF, move || {
            if let Some(stack) = stack.upgrade() {
                stack.imp().items.borrow_mut().retain(|i| i.widget != widget);
                widget.unparent();
                stack.queue_resize();
            }
            done();
        });
    }

    fn is_empty(&self) -> bool {
        self.imp().items.borrow().is_empty()
    }

    /// Only cards that stay take input; the rest of the window clicks through.
    fn update_input_region(&self) {
        let Some(native) = self.native() else { return };
        let Some(surface) = native.surface() else { return };
        let (dx, dy) = native.surface_transform();
        let region = cairo::Region::create();
        for item in self.imp().items.borrow().iter().filter(|i| !i.leaving) {
            let Some(b) = item.widget.compute_bounds(&native) else { continue };
            let left = (f64::from(b.x()) + dx).floor();
            let top = (f64::from(b.y()) + dy).floor();
            let right = (f64::from(b.x() + b.width()) + dx).ceil();
            let bottom = (f64::from(b.y() + b.height()) + dy).ceil();
            let rect = cairo::RectangleInt::new(left as i32, top as i32, (right - left) as i32, (bottom - top) as i32);
            if let Err(e) = region.union_rectangle(&rect) {
                log::warn!("popup input region: {e}");
            }
        }
        surface.set_input_region(Some(&region));
    }
}

struct Popup {
    id: u32,
    card: Card,
    timer: RefCell<Option<glib::SourceId>>,
    deadline: Cell<Option<Instant>>,
    /// Time left on the expiry clock; `None` for popups that wait for the user.
    left: Cell<Option<Duration>>,
    hovered: Cell<bool>,
    reply_wired: Cell<bool>,
}

impl Popup {
    fn stop_timer(&self) {
        if let Some(source) = self.timer.take() {
            source.remove();
        }
    }

    fn pause(&self) {
        self.hovered.set(true);
        if let Some(source) = self.timer.take() {
            source.remove();
            self.left.set(self.deadline.get().map(|d| d.saturating_duration_since(Instant::now())));
        }
    }
}

struct Popups {
    shell: Shell,
    service: Rc<Notifications>,
    window: OnceCell<(gtk::Window, PopupStack)>,
    /// Newest first, like the stack.
    shown: RefCell<Vec<Rc<Popup>>>,
    release: RefCell<Option<glib::SourceId>>,
    ticker: MinuteTicker,
}

pub fn init(shell: &Shell, service: &Rc<Notifications>) {
    let popups = Rc::new(Popups {
        shell: shell.clone(),
        service: service.clone(),
        window: OnceCell::new(),
        shown: RefCell::default(),
        release: RefCell::default(),
        ticker: MinuteTicker::default(),
    });
    let owner = popups.clone();
    service.subscribe(move |event| {
        owner.on_event(event);
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&popups);
    shell.connect_dnd(move |&on| {
        let Some(popups) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if on {
            popups.retire_where(|n| !n.critical());
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&popups);
    shell.connect_locked(move |&locked| {
        let Some(popups) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if locked {
            // Unmap first so `retire_where` -> `stack.remove` jumps synchronously
            // instead of pausing a slide-out animation until the next popup maps.
            if let Some((window, _)) = popups.window.get() {
                window.set_visible(false);
            }
            popups.retire_where(|_| true);
        }
        glib::ControlFlow::Continue
    });
}

impl Popups {
    fn on_event(self: &Rc<Self>, event: &Event) {
        match event {
            Event::Added(n) => {
                if self.service.wants_popup(n) {
                    self.show(n);
                }
            }
            Event::Replaced(n) => match self.find(n.id) {
                Some(popup) if self.service.wants_popup(n) => {
                    popup.card.show(n);
                    self.wire_reply(&popup);
                    self.arm(&popup, n.expiry());
                }
                Some(popup) => self.retire(&popup),
                None if self.service.wants_popup(n) => self.show(n),
                None => {}
            },
            Event::Removed(id) => {
                if let Some(popup) = self.find(*id) {
                    self.retire(&popup);
                }
            }
            Event::Icon(n) => {
                if let Some(popup) = self.find(n.id) {
                    popup.card.set_icon(n);
                }
            }
            // The centre lists everything itself.
            Event::Panel(true) => self.retire_where(|_| true),
            Event::Panel(false) | Event::Read => {}
        }
    }

    fn find(&self, id: u32) -> Option<Rc<Popup>> {
        self.shown.borrow().iter().find(|p| p.id == id).cloned()
    }

    fn window(&self) -> &(gtk::Window, PopupStack) {
        self.window.get_or_init(|| {
            let stack = PopupStack::new();
            let surface = crate::widgets::RevealBin::new(crate::widgets::Reveal::Fade, &stack);
            let window = gtk::Window::builder()
                .application(self.shell.app())
                .css_classes(["yamato-popups"])
                .child(&surface)
                .build();
            window.init_layer_shell();
            window.set_namespace(Some("yamato-popups"));
            window.set_layer(Layer::Overlay);
            window.set_keyboard_mode(KeyboardMode::None);
            // Full height below the bar, so cards never resize the surface while they
            // move; the input region keeps the empty part click-through.
            for edge in [Edge::Top, Edge::Right, Edge::Bottom] {
                window.set_anchor(edge, true);
            }
            (window, stack)
        })
    }

    fn show(self: &Rc<Self>, n: &Rc<Notification>) {
        if let Some(id) = self.release.take() {
            id.remove();
        }
        self.make_room();
        let weak = Rc::downgrade(self);
        let id = n.id;
        let card = Card::new(&self.service, n, Kind::Popup, move |key| {
            if let Some(popups) = weak.upgrade() {
                popups.act(id, key);
            }
        });
        let popup = Rc::new(Popup {
            id,
            card,
            timer: RefCell::default(),
            deadline: Cell::default(),
            left: Cell::default(),
            hovered: Cell::default(),
            reply_wired: Cell::new(false),
        });
        self.connect_pointer(&popup);
        self.shown.borrow_mut().insert(0, popup.clone());
        let (window, stack) = self.window();
        stack.push_front(popup.card.root());
        self.arm(&popup, n.expiry());
        if !window.is_visible() {
            window.set_monitor(self.shell.focused_monitor().as_ref());
            window.present();
        }
        let weak = Rc::downgrade(self);
        self.ticker.start(move || {
            if let Some(popups) = weak.upgrade() {
                popups.refresh_times();
            }
        });
    }

    fn make_room(self: &Rc<Self>) {
        loop {
            let oldest = {
                let shown = self.shown.borrow();
                if shown.len() < MAX_CARDS {
                    return;
                }
                shown.iter().rev().find(|p| !p.card.notification().critical()).or(shown.last()).cloned()
            };
            match oldest {
                Some(popup) => self.retire(&popup),
                None => return,
            }
        }
    }

    fn connect_pointer(self: &Rc<Self>, popup: &Rc<Popup>) {
        let root = popup.card.root();
        let swiped = Rc::new(Cell::new(false));
        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
        let (popups_d, weak_d, swiped_u) = (Rc::downgrade(self), Rc::downgrade(popup), swiped.clone());
        drag.connect_drag_update(move |_, dx, _| {
            if dx.abs() < 6.0 && !swiped_u.get() {
                return;
            }
            swiped_u.set(true);
            if let (Some(popups), Some(popup)) = (popups_d.upgrade(), weak_d.upgrade()) {
                let w = f64::from(popup.card.root().width().max(200));
                if let Some((_, stack)) = popups.window.get() {
                    stack.set_drag(popup.card.root(), (dx / w).max(-0.06));
                }
            }
        });
        let (popups_e, weak_e, swiped_e) = (Rc::downgrade(self), Rc::downgrade(popup), swiped.clone());
        drag.connect_drag_end(move |_, _, _| {
            if !swiped_e.get() {
                return;
            }
            if let (Some(popups), Some(popup)) = (popups_e.upgrade(), weak_e.upgrade())
                && let Some((_, stack)) = popups.window.get()
                && stack.release_drag(popup.card.root())
            {
                popups.retire(&popup);
            }
            let flag = swiped_e.clone();
            glib::idle_add_local_once(move || flag.set(false));
        });
        let (popups_c, weak_c, swiped_c) = (Rc::downgrade(self), Rc::downgrade(popup), swiped.clone());
        drag.connect_cancel(move |_, _| {
            if swiped_c.replace(false)
                && let (Some(popups), Some(popup)) = (popups_c.upgrade(), weak_c.upgrade())
                && let Some((_, stack)) = popups.window.get()
            {
                stack.release_drag(popup.card.root());
            }
        });
        root.add_controller(drag);

        let click = gtk::GestureClick::builder().button(0).build();
        let (popups, weak, swiped_k) = (Rc::downgrade(self), Rc::downgrade(popup), swiped);
        click.connect_released(move |gesture, _, x, y| {
            if swiped_k.get() {
                return;
            }
            if let (Some(popups), Some(popup)) = (popups.upgrade(), weak.upgrade()) {
                popups.clicked(&popup, gesture.current_button(), x, y);
            }
        });
        root.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(popup);
        motion.connect_enter(move |_, _, _| {
            if let Some(popup) = weak.upgrade() {
                popup.pause();
            }
        });
        let (popups, weak) = (Rc::downgrade(self), Rc::downgrade(popup));
        motion.connect_leave(move |_| {
            if let (Some(popups), Some(popup)) = (popups.upgrade(), weak.upgrade()) {
                popups.resume(&popup);
            }
        });
        self.wire_reply(popup);
        root.add_controller(motion);
    }

    fn wire_reply(self: &Rc<Self>, popup: &Rc<Popup>) {
        if popup.reply_wired.get() {
            return;
        }
        let Some(entry) = popup.card.reply_entry() else { return };
        popup.reply_wired.set(true);
        // Inline reply inside a toast: grant on-demand keyboard focus while the
        // entry is active and hold the auto-dismiss timer so typing is never cut off.
        let entry_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_PRIMARY)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let (popups_rc, weak_rc) = (Rc::downgrade(self), Rc::downgrade(popup));
        entry_click.connect_pressed(move |_, _, _, _| {
            if let (Some(popups), Some(popup)) = (popups_rc.upgrade(), weak_rc.upgrade()) {
                popup.pause();
                if let Some((win, _)) = popups.window.get() {
                    win.set_keyboard_mode(KeyboardMode::OnDemand);
                }
            }
        });
        entry.add_controller(entry_click);
        let focus = gtk::EventControllerFocus::new();
        let (popups_fl, weak_fl) = (Rc::downgrade(self), Rc::downgrade(popup));
        focus.connect_leave(move |_| {
            if let (Some(popups), Some(popup)) = (popups_fl.upgrade(), weak_fl.upgrade()) {
                if let Some((win, _)) = popups.window.get() {
                    win.set_keyboard_mode(KeyboardMode::None);
                }
                popups.resume(&popup);
            }
        });
        entry.add_controller(focus);
    }

    /// Primary runs the default action (or retires the popup into history), while
    /// middle / secondary dismisses it from history. Buttons, entries and links claim their own.
    fn clicked(self: &Rc<Self>, popup: &Rc<Popup>, button: u32, x: f64, y: f64) {
        let on_control = popup
            .card
            .root()
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|w| {
                w.ancestor(gtk::Button::static_type()).is_some()
                    || w.ancestor(gtk::Entry::static_type()).is_some()
                    || w.is::<gtk::Entry>()
            });
        match button {
            gdk::BUTTON_MIDDLE | gdk::BUTTON_SECONDARY => self.service.dismiss(popup.id),
            gdk::BUTTON_PRIMARY if !on_control => {
                if popup.card.notification().has_default() {
                    self.act(popup.id, "default");
                } else {
                    self.retire(popup);
                }
            }
            _ => {}
        }
    }

    fn act(self: &Rc<Self>, id: u32, key: &str) {
        self.service.invoke(id, key);
        // Resident notifications stay in the history, but the popup has done its job.
        if let Some(popup) = self.find(id) {
            self.retire(&popup);
        }
    }

    fn arm(self: &Rc<Self>, popup: &Rc<Popup>, after: Option<Duration>) {
        popup.stop_timer();
        popup.left.set(after);
        if !popup.hovered.get() {
            self.run_timer(popup);
        }
    }

    fn run_timer(self: &Rc<Self>, popup: &Rc<Popup>) {
        popup.stop_timer();
        let Some(left) = popup.left.get() else { return };
        popup.deadline.set(Some(Instant::now() + left));
        let (popups, weak) = (Rc::downgrade(self), Rc::downgrade(popup));
        let source = glib::timeout_add_local_once(left, move || {
            if let (Some(popups), Some(popup)) = (popups.upgrade(), weak.upgrade()) {
                // The source is done; forget it so nothing removes it twice.
                popup.timer.take();
                popups.retire(&popup);
            }
        });
        *popup.timer.borrow_mut() = Some(source);
    }

    fn resume(self: &Rc<Self>, popup: &Rc<Popup>) {
        popup.hovered.set(false);
        if let Some(left) = popup.left.get() {
            popup.left.set(Some(left.max(MIN_RESUME)));
            self.run_timer(popup);
        }
    }

    /// Takes a popup off the screen. The notification stays in the history unless
    /// it is transient, which lives only as long as its popup.
    fn retire(self: &Rc<Self>, popup: &Rc<Popup>) {
        let was_shown = {
            let mut shown = self.shown.borrow_mut();
            let before = shown.len();
            shown.retain(|p| !Rc::ptr_eq(p, popup));
            shown.len() < before
        };
        if !was_shown {
            return;
        }
        popup.stop_timer();
        if self.shown.borrow().is_empty() {
            self.ticker.stop();
        }
        if let Some((_, stack)) = self.window.get() {
            let weak = Rc::downgrade(self);
            stack.remove(popup.card.root(), move || {
                glib::idle_add_local_once(move || {
                    if let Some(popups) = weak.upgrade() {
                        popups.hide_if_empty();
                    }
                });
            });
        }
        let n = popup.card.notification();
        if n.transient {
            self.service.close(n.id, Reason::Expired);
        }
    }

    fn retire_where(self: &Rc<Self>, pred: impl Fn(&Notification) -> bool) {
        let leaving: Vec<Rc<Popup>> = self
            .shown
            .borrow()
            .iter()
            .filter(|p| pred(&p.card.notification()))
            .cloned()
            .collect();
        for popup in leaving {
            self.retire(&popup);
        }
    }

    fn hide_if_empty(self: &Rc<Self>) {
        if let Some((window, stack)) = self.window.get()
            && self.shown.borrow().is_empty()
            && stack.is_empty()
        {
            window.set_visible(false);
            if self.release.borrow().is_none() {
                let weak = Rc::downgrade(self);
                let id = glib::timeout_add_local_once(Duration::from_millis(550), move || {
                    if let Some(popups) = weak.upgrade() {
                        popups.release.take();
                        if let Some((window, stack)) = popups.window.get()
                            && !window.is_visible()
                            && popups.shown.borrow().is_empty()
                            && stack.is_empty()
                        {
                            WidgetExt::unrealize(window);
                            crate::util::trim_heap();
                        }
                    }
                });
                self.release.replace(Some(id));
            }
        }
    }

    fn refresh_times(&self) {
        let now = Local::now();
        for popup in self.shown.borrow().iter() {
            popup.card.refresh_time(now);
        }
    }
}
