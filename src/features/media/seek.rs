//! The media panel's seek bar: a hairline track whose knob grows under the pointer;
//! click or drag to seek. Keyboard seeking is handled by the panel (Left/Right).

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};
use super::cava::Spectrum;

const LINE: f32 = 2.0;
const KNOB: f32 = 1.5;
const KNOB_GROW: f32 = 3.0;
/// Room left and right so the grown knob is never clipped.
const INSET: f32 = KNOB + KNOB_GROW;

type SeekFn = Box<dyn Fn(f64)>;
type PreviewFn = Box<dyn Fn(Option<f64>)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SeekBar {
        pub fraction: Cell<f64>,
        /// Fraction under the pointer while dragging.
        pub preview: Cell<Option<f64>>,
        pub hovered: Cell<bool>,
        pub grow: Cell<f64>,
        pub grow_anim: OnceCell<Anim>,
        pub spectrum: OnceCell<glib::WeakRef<Spectrum>>,
        pub on_seek: RefCell<Option<SeekFn>>,
        pub on_preview: RefCell<Option<PreviewFn>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SeekBar {
        const NAME: &'static str = "YamatoMediaSeek";
        type Type = super::SeekBar;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("media-seek");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for SeekBar {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for SeekBar {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let span = w - 2.0 * INSET;
            if span <= 0.0 || h <= 0.0 {
                return;
            }
            let color = obj.color();
            let track = gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * 0.22);
            let f = self.preview.get().unwrap_or(self.fraction.get()).clamp(0.0, 1.0) as f32;
            let cy = h / 2.0;
            if self.spectrum.get().is_some() {
                let r = 1.45 + self.grow.get() as f32 * 1.3;
                let x = INSET + span * f;
                let rect = graphene::Rect::new(x - r, 1., 2. * r, h - 2.);
                let clip = gsk::RoundedRect::from_rect(rect, r);
                snapshot.push_rounded_clip(&clip);
                snapshot.append_color(&color, &rect);
                snapshot.pop();
                return;
            }
            let line = graphene::Rect::new(INSET, cy - LINE / 2.0, span, LINE);
            let square = crate::widgets::square_corners();
            if !square {
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(line, LINE / 2.0));
            }
            snapshot.append_color(&track, &line);
            snapshot.append_color(&color, &graphene::Rect::new(INSET, cy - LINE / 2.0, span * f, LINE));
            if !square {
                snapshot.pop();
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
    /// Position within the track (0..1); CSS `color` is the fill and the knob.
    pub struct SeekBar(ObjectSubclass<imp::SeekBar>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SeekBar {
    pub(super) fn attach_spectrum(&self, spectrum: &Spectrum) {
        self.imp().spectrum.get_or_init(|| spectrum.downgrade());
        self.update_spectrum();
    }

    fn update_spectrum(&self) {
        let imp = self.imp();
        if let Some(area) = imp.spectrum.get().and_then(|weak| weak.upgrade()) {
            let fraction = imp.preview.get().unwrap_or(imp.fraction.get());
            area.imp().playhead.set(Some(fraction as f32));
            area.queue_draw();
        }
    }
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Ignored while the user drags.
    pub fn set_fraction(&self, fraction: f64) {
        let imp = self.imp();
        if imp.preview.get().is_some() || imp.fraction.replace(fraction) == fraction {
            return;
        }
        self.update_property(&[gtk::accessible::Property::ValueNow(fraction * 100.0)]);
        self.update_spectrum();
        self.queue_draw();
    }

    /// Called with the chosen fraction when a click or drag ends.
    pub fn connect_seek(&self, f: impl Fn(f64) + 'static) {
        *self.imp().on_seek.borrow_mut() = Some(Box::new(f));
    }

    /// Called with the fraction under the pointer while dragging, `None` at the end.
    pub fn connect_preview(&self, f: impl Fn(Option<f64>) + 'static) {
        *self.imp().on_preview.borrow_mut() = Some(Box::new(f));
    }

    fn setup(&self) {
        crate::util::set_pointer(self);
        self.update_property(&[
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueMax(100.0),
        ]);
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_, x, _| bar.preview(Some(bar.fraction_at(x)))
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |gesture, dx, _| {
                if let Some((x, _)) = gesture.start_point() {
                    bar.preview(Some(bar.fraction_at(x + dx)));
                }
            }
        ));
        // A cancelled drag ends without seeking.
        drag.connect_cancel(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_, _| bar.preview(None)
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_, _, _| {
                let Some(f) = bar.imp().preview.get() else { return };
                bar.preview(None);
                bar.set_fraction(f);
                if let Some(on_seek) = bar.imp().on_seek.borrow().as_ref() {
                    on_seek(f);
                }
            }
        ));
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_, _, _| {
                bar.imp().hovered.set(true);
                bar.update_grow();
            }
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_| {
                bar.imp().hovered.set(false);
                bar.update_grow();
            }
        ));
        self.add_controller(motion);

        // Wheel over the seek bar nudges the track ±2% per notch.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let carry = Cell::new(0.0);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, dy| {
                let (whole, rest) = crate::features::workspaces::notches(carry.get(), dy);
                carry.set(rest);
                if whole != 0 {
                    let next = (bar.imp().fraction.get() - f64::from(whole) * 0.02).clamp(0.0, 1.0);
                    bar.set_fraction(next);
                    if let Some(on_seek) = bar.imp().on_seek.borrow().as_ref() {
                        on_seek(next);
                    }
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);
    }

    fn fraction_at(&self, x: f64) -> f64 {
        let span = (self.width() as f64 - 2.0 * INSET as f64).max(1.0);
        ((x - INSET as f64) / span).clamp(0.0, 1.0)
    }

    fn preview(&self, fraction: Option<f64>) {
        self.imp().preview.set(fraction);
        self.update_spectrum();
        if let Some(f) = self.imp().on_preview.borrow().as_ref() {
            f(fraction);
        }
        self.update_grow();
        self.queue_draw();
    }

    fn update_grow(&self) {
        let imp = self.imp();
        let target = if imp.hovered.get() || imp.preview.get().is_some() { 1.0 } else { 0.0 };
        let anim = imp.grow_anim.get_or_init(|| {
            let anim = Anim::new(self, 0.0, Motion::Quick);
            let weak = self.downgrade();
            anim.connect_update(move |v| {
                if let Some(bar) = weak.upgrade() {
                    bar.imp().grow.set(v);
                    bar.queue_draw();
                }
            });
            anim
        });
        anim.animate_to(target);
    }
}
