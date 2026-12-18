//! Volume slider: a thin track with a round knob that springs to clicks, keys, scroll
//! and outside changes and follows the pointer while dragged. Left/Right step, Home
//! and End jump to the ends; Up/Down are left for moving between rows.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

const LINE: f32 = 3.0;
const KNOB: f32 = 4.0;
const KNOB_GROW: f32 = 2.0;
/// Room left and right so the grown knob is never clipped.
const INSET: f32 = KNOB + KNOB_GROW;
/// Outside updates wait this long after the user's last change, so echoes of
/// earlier writes cannot pull the knob back.
const QUIET_US: i64 = 300_000;

/// Receives the new value and whether the user changed it.
type ValueFn = Box<dyn Fn(f64, bool)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Slider {
        pub value: Cell<f64>,
        pub max: Cell<f64>,
        pub step: Cell<f64>,
        /// Where the knob is drawn (animated towards `value`).
        pub shown: Cell<f64>,
        pub shown_anim: OnceCell<Anim>,
        pub grow: Cell<f64>,
        pub grow_anim: OnceCell<Anim>,
        pub dragging: Cell<bool>,
        pub hovered: Cell<bool>,
        pub focused: Cell<bool>,
        pub quiet_until: Cell<i64>,
        /// Latest outside value held back while the user is busy.
        pub pending: Cell<Option<f64>>,
        pub settle: RefCell<Option<glib::SourceId>>,
        pub on_value: RefCell<Option<ValueFn>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Slider {
        const NAME: &'static str = "YamatoAudioSlider";
        type Type = super::Slider;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("audio-slider");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for Slider {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for Slider {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let span = w - 2.0 * INSET;
            if span <= 0.0 || h <= 0.0 {
                return;
            }
            let color = obj.color();
            let faded = |alpha: f32| gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * alpha);
            let max = self.max.get().max(f64::EPSILON);
            let f = (self.shown.get() / max).clamp(0.0, 1.0) as f32;
            let cy = h / 2.0;
            if obj.has_css_class("control-scale") {
                let height = (12. + 6. * self.grow.get() as f32).min(h);
                let rect = graphene::Rect::new(INSET, cy - height / 2., span, height);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, height * 0.5));
                snapshot.append_color(&faded(0.17), &rect);
                let fill = graphene::Rect::new(rect.x(), rect.y(), span * f, height);
                if f > 0. {
                    snapshot.append_linear_gradient(&fill, &graphene::Point::new(0., rect.y()),
                        &graphene::Point::new(0., rect.y() + height),
                        &[gsk::ColorStop::new(0., color), gsk::ColorStop::new(1., faded(0.78))]);
                    snapshot.append_color(&gdk::RGBA::new(1., 1., 1., 0.38),
                        &graphene::Rect::new(rect.x(), rect.y(), span * f, 1.));
                }
                if max > 1. {
                    snapshot.append_color(&gdk::RGBA::new(0.02, 0.07, 0.11, 0.72),
                        &graphene::Rect::new(INSET + span / max as f32 - 1., rect.y(), 2., height));
                }
                snapshot.pop();
                return;
            }
            let line = graphene::Rect::new(INSET, cy - LINE / 2.0, span, LINE);
            let square = crate::widgets::square_corners();
            if !square {
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(line, LINE / 2.0));
            }
            snapshot.append_color(&faded(0.22), &line);
            snapshot.append_color(&color, &graphene::Rect::new(INSET, cy - LINE / 2.0, span * f, LINE));
            if !square {
                snapshot.pop();
            }
            if max > 1.0 {
                // A notch at 100 %, sticking out of the track so it shows over the fill.
                let x = INSET + span * (1.0 / max) as f32;
                let tall = LINE + 6.0;
                snapshot.append_color(&faded(0.45), &graphene::Rect::new(x - 0.5, cy - tall / 2.0, 1.0, tall));
            }
            let r = KNOB + KNOB_GROW * self.grow.get() as f32;
            let knob = graphene::Rect::new(INSET + span * f - r, cy - r, 2.0 * r, 2.0 * r);
            if !square {
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(knob, r));
            }
            snapshot.append_color(&color, &knob);
            if !square {
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    /// A level from 0 to `max` (1.0 = 100 %); CSS `color` is the fill and the knob.
    pub struct Slider(ObjectSubclass<imp::Slider>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Slider {
    pub fn new(max: f64, step: f64) -> Self {
        let slider: Self = glib::Object::new();
        slider.imp().max.set(max);
        slider.imp().step.set(step);
        slider.update_property(&[gtk::accessible::Property::ValueMax(max * 100.0)]);
        slider
    }

    /// A new upper end and wheel/key step (settings changed); redrawn at once.
    pub fn set_range(&self, max: f64, step: f64) {
        let imp = self.imp();
        if imp.max.get() == max && imp.step.get() == step {
            return;
        }
        imp.max.set(max);
        imp.step.set(step);
        self.update_property(&[gtk::accessible::Property::ValueMax(max * 100.0)]);
        self.queue_draw();
    }

    /// Shows an outside value; held back while the user drags or just changed it.
    pub fn set_value(&self, value: f64) {
        let imp = self.imp();
        if imp.dragging.get() {
            imp.pending.set(Some(value));
            return;
        }
        if glib::monotonic_time() < imp.quiet_until.get() {
            imp.pending.set(Some(value));
            self.schedule_settle();
            return;
        }
        imp.pending.set(None);
        self.apply(value, false);
    }

    /// Called whenever the value changes, with `true` when the user changed it.
    pub fn connect_value(&self, f: impl Fn(f64, bool) + 'static) {
        *self.imp().on_value.borrow_mut() = Some(Box::new(f));
    }

    fn setup(&self) {
        self.set_focusable(true);
        crate::util::set_pointer(self);
        self.update_property(&[
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueNow(0.0),
        ]);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_, x, _| {
                slider.grab_focus();
                slider.imp().dragging.set(true);
                slider.update_grow();
                slider.user_set(slider.value_at(x), false);
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |gesture, dx, _| {
                if let Some((x, _)) = gesture.start_point() {
                    slider.user_set(slider.value_at(x + dx), true);
                }
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_, _, _| slider.end_drag()
        ));
        drag.connect_cancel(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_, _| slider.end_drag()
        ));
        self.add_controller(drag);

        // Middle click snaps cleanly to 100% (handy when max > 100%).
        let mid = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
        mid.connect_pressed(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_, _, _, _| {
                let target = 1.0_f64.min(slider.imp().max.get());
                slider.user_set(target, false);
            }
        ));
        self.add_controller(mid);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let carry = Cell::new(0.0);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, dy| {
                let (whole, rest) = crate::features::workspaces::notches(carry.get(), dy);
                carry.set(rest);
                if whole != 0 {
                    slider.nudge(-f64::from(whole) * slider.imp().step.get());
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                let imp = slider.imp();
                match key {
                    gdk::Key::Left | gdk::Key::KP_Left => slider.nudge(-imp.step.get()),
                    gdk::Key::Right | gdk::Key::KP_Right => slider.nudge(imp.step.get()),
                    gdk::Key::Home | gdk::Key::KP_Home => slider.user_set(0.0, false),
                    gdk::Key::End | gdk::Key::KP_End => slider.user_set(imp.max.get(), false),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(keys);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_, _, _| {
                slider.imp().hovered.set(true);
                slider.update_grow();
            }
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_| {
                slider.imp().hovered.set(false);
                slider.update_grow();
            }
        ));
        self.add_controller(motion);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_| {
                slider.imp().focused.set(true);
                slider.update_grow();
            }
        ));
        focus.connect_leave(glib::clone!(
            #[weak(rename_to = slider)]
            self,
            move |_| {
                slider.imp().focused.set(false);
                slider.update_grow();
            }
        ));
        self.add_controller(focus);
    }

    fn value_at(&self, x: f64) -> f64 {
        let span = (self.width() as f64 - 2.0 * INSET as f64).max(1.0);
        ((x - INSET as f64) / span).clamp(0.0, 1.0) * self.imp().max.get()
    }

    /// Steps from the current value; never pushes past `max`, but a level already
    /// above it (set elsewhere) can still be stepped down.
    fn nudge(&self, delta: f64) {
        let imp = self.imp();
        let value = imp.value.get();
        let ceiling = imp.max.get().max(value);
        self.user_set((value + delta).clamp(0.0, ceiling), false);
    }

    /// A change by the user: shown at once (the knob tracks the pointer while
    /// dragging, springs otherwise) and reported.
    fn user_set(&self, value: f64, track: bool) {
        let imp = self.imp();
        let value = (value * 100.0).round() / 100.0;
        imp.quiet_until.set(glib::monotonic_time() + QUIET_US);
        // Anything held back is older than this.
        imp.pending.set(None);
        if track {
            self.shown_anim().jump(value);
        }
        self.apply(value, true);
    }

    fn apply(&self, value: f64, user: bool) {
        let imp = self.imp();
        if imp.value.replace(value) == value {
            return;
        }
        self.update_property(&[gtk::accessible::Property::ValueNow(value * 100.0)]);
        self.shown_anim().animate_to(value);
        if let Some(f) = imp.on_value.borrow().as_ref() {
            f(value, user);
        }
    }

    fn end_drag(&self) {
        let imp = self.imp();
        if !imp.dragging.replace(false) {
            return;
        }
        imp.quiet_until.set(glib::monotonic_time() + QUIET_US);
        self.update_grow();
        if imp.pending.get().is_some() {
            self.schedule_settle();
        }
    }

    /// Applies the held-back value once the user has been quiet for a while.
    fn schedule_settle(&self) {
        let imp = self.imp();
        if imp.settle.borrow().is_some() {
            return;
        }
        let wait = (imp.quiet_until.get() - glib::monotonic_time()).max(0) + 20_000;
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(Duration::from_micros(wait as u64), move || {
            let Some(slider) = weak.upgrade() else { return };
            slider.imp().settle.take();
            if let Some(value) = slider.imp().pending.take() {
                // Re-checks the drag and quiet state, rescheduling if needed.
                slider.set_value(value);
            }
        });
        *imp.settle.borrow_mut() = Some(id);
    }

    fn shown_anim(&self) -> &Anim {
        let imp = self.imp();
        imp.shown_anim.get_or_init(|| {
            let anim = Anim::new(self, imp.shown.get(), Motion::Quick);
            let weak = self.downgrade();
            anim.connect_update(move |v| {
                if let Some(slider) = weak.upgrade() {
                    slider.imp().shown.set(v);
                    slider.queue_draw();
                }
            });
            anim
        })
    }

    fn update_grow(&self) {
        let imp = self.imp();
        let active = imp.hovered.get() || imp.dragging.get() || imp.focused.get();
        let anim = imp.grow_anim.get_or_init(|| {
            let anim = Anim::new(self, 0.0, Motion::Quick);
            let weak = self.downgrade();
            anim.connect_update(move |v| {
                if let Some(slider) = weak.upgrade() {
                    slider.imp().grow.set(v);
                    slider.queue_draw();
                }
            });
            anim
        });
        anim.animate_to(if active { 1.0 } else { 0.0 });
    }
}
