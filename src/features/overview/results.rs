//! The entry and result selection are always live. Only the previous paint
//! below the entry participates in the transition, never its input widgets.
use std::cell::{Cell, OnceCell, RefCell};

use crate::anim::{self, Anim, Motion};
use gtk::{
    glib,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
    subclass::prelude::*,
};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Results {
        pub content: OnceCell<gtk::Box>,
        pub header: OnceCell<gtk::Box>,
        pub progress: OnceCell<Anim>,
        pub last: RefCell<Option<gsk::RenderNode>>,
        pub previous: RefCell<Option<gsk::RenderNode>>,
        pub start: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Results {
        const NAME: &'static str = "YamatoSearchResults";
        type Type = super::Results;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Results {
        fn dispose(&self) {
            if let Some(c) = self.content.get().filter(|c| c.parent().is_some()) {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Results {
        fn measure(&self, orientation: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
            let Some(content) = self.content.get() else { return (0, 0, -1, -1) };
            let measured = content.measure(orientation, size);
            if self.previous.borrow().is_none() {
                return measured;
            }
            let (w, h) = self.start.get();
            let from = if orientation == gtk::Orientation::Horizontal { w } else { h };
            let value = super::interpolate(from, measured.1, self.obj().progress());
            (value, value, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(content) = self.content.get() else { return };
            if self.previous.borrow().is_none() {
                content.allocate(width, height, baseline, None);
                return;
            }
            // Allocate the final rows at full size, revealing them from the top.
            // Wider workspace grids stay centred as the layer contracts.
            let w = content.measure(gtk::Orientation::Horizontal, -1).1;
            let h = content.measure(gtk::Orientation::Vertical, w).1.max(height);
            let transform = gsk::Transform::new().translate(&Point::new(((width - w) / 2) as f32, 0.));
            content.allocate(w, h, baseline, Some(transform));
        }

        fn snapshot(&self, snap: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(content) = self.content.get() else { return };
            let now = gtk::Snapshot::new();
            obj.snapshot_child(content, &now);
            let Some(node) = now.to_node() else { return };
            // Never retain an earlier cross-fade when typing quickly.
            self.last.replace(Some(node.clone()));
            let old = self.previous.borrow();
            let t = (obj.progress() * 1.6).min(1.);
            let Some(prev) = old.as_ref().filter(|_| t < 1.) else {
                snap.append_node(&node);
                return;
            };
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let cut = self
                .header
                .get()
                .and_then(|b| b.compute_bounds(&*obj))
                .map_or(0., |r| (r.y() + r.height()).ceil().clamp(0., h));
            snap.push_clip(&Rect::new(0., 0., w, cut));
            snap.append_node(&node);
            snap.pop();
            if cut >= h {
                return;
            }
            snap.push_clip(&Rect::new(0., cut, w, h - cut));
            snap.push_cross_fade(t);
            snap.save();
            snap.translate(&Point::new(((obj.width() - self.start.get().0) / 2) as f32, (-6. * t).round() as f32));
            snap.append_node(prev);
            snap.restore();
            snap.pop();
            snap.append_node(&node);
            snap.pop();
            snap.pop();
        }

        fn unmap(&self) {
            self.obj().reset();
            self.parent_unmap();
        }
    }
}

glib::wrapper! {
    pub struct Results(ObjectSubclass<imp::Results>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn interpolate(from: i32, to: i32, progress: f64) -> i32 {
    (from as f64 + (to - from) as f64 * progress.clamp(0., 1.)).round() as i32
}

impl Results {
    pub fn new(content: &gtk::Box, header: &gtk::Box) -> Self {
        let obj: Self = glib::Object::new();
        content.set_parent(&obj);
        obj.set_halign(gtk::Align::Center);
        obj.set_overflow(gtk::Overflow::Hidden);
        obj.imp().content.get_or_init(|| content.clone());
        obj.imp().header.get_or_init(|| header.clone());
        let anim = Anim::new(&obj, 1., Motion::Quick).with_epsilon(0.002);
        let weak = obj.downgrade();
        anim.connect_update(move |p| {
            if let Some(obj) = weak.upgrade() {
                if p >= 1. {
                    obj.imp().previous.take();
                }
                obj.queue_resize();
                obj.queue_draw();
            }
        });
        obj.imp().progress.get_or_init(|| anim);
        obj
    }

    fn progress(&self) -> f64 {
        self.imp().progress.get().map_or(1., |a| a.value().clamp(0., 1.))
    }

    pub fn reset(&self) {
        let imp = self.imp();
        imp.last.take();
        imp.previous.take();
        if let Some(a) = imp.progress.get().filter(|a| a.is_running()) {
            a.jump(1.);
        }
    }

    pub fn transition(&self) {
        let imp = self.imp();
        if !self.is_mapped() || !anim::motion().enabled {
            self.reset();
            return;
        }
        let Some(node) = imp.last.take() else { return };
        imp.start.set((self.width(), self.height()));
        imp.previous.replace(Some(node));
        if let Some(a) = imp.progress.get() {
            a.jump(0.);
            a.animate_to(1.);
        }
    }
}

#[test]
fn search_bounds_are_monotone_and_do_not_overshoot() {
    for (from, to) in [(654, 86), (86, 646), (2360, 514), (640, 640)] {
        assert_eq!(interpolate(from, to, -1.), from);
        assert_eq!(interpolate(from, to, 1.04), to);
        let mut previous = from;
        for n in 1..=100 {
            let current = interpolate(from, to, n as f64 / 100.);
            assert!((current - previous) * (to - from) >= 0);
            previous = current;
        }
    }
}
