//! The row of workspace items with a sliding mark under the active one. The mark is
//! allocated once at its target and drawn shifted to where its spring is, so
//! sliding never relayouts.

use std::cell::{Cell, OnceCell};

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Strip {
        pub items: gtk::Box,
        pub indicator: gtk::Box,
        /// The indicator's drawn left edge.
        pub spring: OnceCell<Anim>,
        pub active: Cell<Option<usize>>,
        /// The indicator's allocated left edge; `None` hides it.
        pub placed: Cell<Option<f64>>,
        /// Place the indicator without sliding on the next allocation.
        pub jump: Cell<bool>,
        pub sheen: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Strip {
        const NAME: &'static str = "YamatoWsStrip";
        type Type = super::Strip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("wsstrip");
        }
    }

    impl ObjectImpl for Strip {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.indicator.add_css_class("ws-indicator");
            self.indicator.set_can_target(false);
            // Parented first, so it draws behind the items.
            self.indicator.set_parent(&*obj);
            self.items.add_css_class("ws-items");
            self.items.set_parent(&*obj);
            self.jump.set(true);

            let spring = Anim::new(&*obj, 0.0, Motion::Quick).with_epsilon(0.05);
            let weak = obj.downgrade();
            spring.connect_update(move |_| {
                if let Some(strip) = weak.upgrade() {
                    strip.queue_draw();
                }
            });
            self.spring.get_or_init(|| spring);
        }

        fn dispose(&self) {
            self.indicator.unparent();
            self.items.unparent();
        }
    }

    impl WidgetImpl for Strip {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (min, nat, _, _) = self.items.measure(orientation, for_size);
            if orientation == gtk::Orientation::Horizontal {
                return (min, nat, -1, -1);
            }
            let (_, mark, _, _) = self.indicator.measure(orientation, -1);
            (min.max(mark), nat.max(mark), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.items.allocate(width, height, baseline, None);
            self.place_indicator(height);
        }

        fn unmap(&self) {
            self.parent_unmap();
            // Shown again later, the indicator should not slide in from stale values.
            self.jump.set(true);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            if let Some(at) = self.placed.get()
                && let Some(spring) = self.spring.get()
            {
                let shift = spring.value() - at;
                let stretch = 1.0 + (spring.velocity().abs() / 1400.0).min(0.45) as f32;
                if shift.abs() < 0.01 && (stretch - 1.0) < 0.005 {
                    obj.snapshot_child(&self.indicator, snapshot);
                } else {
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(shift as f32, 0.0));
                    if stretch > 1.005
                        && let Some(b) = self.indicator.compute_bounds(&*obj)
                    {
                        let cx = b.x() + b.width() / 2.0;
                        let cy = b.y() + b.height() / 2.0;
                        snapshot.translate(&graphene::Point::new(cx, cy));
                        snapshot.scale(stretch, 1.0);
                        snapshot.translate(&graphene::Point::new(-cx, -cy));
                    }
                    obj.snapshot_child(&self.indicator, snapshot);
                    snapshot.restore();
                }
            }
            obj.snapshot_child(&self.items, snapshot);
            let t = self.sheen.get();
            if t > 0. && let Some(i) = self.active.get()
                && let Some(rect) = super::children(&self.items).nth(i).and_then(|item| item.compute_bounds(&*obj))
            {
                let pos = rect.x() - 14. + t * (rect.width() + 28.);
                let focus = graphene::Point::new(pos, rect.y() + rect.height() / 2.);
                let clear = gtk::gdk::RGBA::new(0.77, 0.95, 1., 0.);
                let tint = gtk::gdk::RGBA::new(0.77, 0.95, 1., 0.46);
                snapshot.append_radial_gradient(&rect, &focus, 14., 17., 0., 1., &[
                    gsk::ColorStop::new(0., tint), gsk::ColorStop::new(1., clear)
                ]);
            }
        }
    }

    impl Strip {
        /// Centres the indicator under the active item, at the bottom.
        fn place_indicator(&self, height: i32) {
            let obj = self.obj();
            let (_, width, _, _) = self.indicator.measure(gtk::Orientation::Horizontal, -1);
            let (_, mark, _, _) = self.indicator.measure(gtk::Orientation::Vertical, width);
            let target = self
                .active
                .get()
                .and_then(|i| super::children(&self.items).nth(i))
                .and_then(|item| item.compute_bounds(&*obj))
                .map(|b| (b.x() + (b.width() - width as f32) / 2.0).round());
            let at = gsk::Transform::new().translate(&graphene::Point::new(
                target.unwrap_or(0.0),
                (height - mark).max(0) as f32,
            ));
            self.indicator.allocate(width, mark, -1, Some(at));

            let target = target.map(f64::from);
            self.placed.set(target);
            let (Some(x), Some(spring)) = (target, self.spring.get()) else {
                return;
            };
            if self.jump.replace(false) {
                spring.jump(x);
            } else if (spring.target() - x).abs() > 0.5 {
                spring.animate_to(x);
            }
        }
    }
}

glib::wrapper! {
    pub struct Strip(ObjectSubclass<imp::Strip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Strip {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Replaces the items; the indicator slides from where it was drawn.
    pub fn set_items(&self, items: &[impl IsA<gtk::Widget>]) {
        let imp = self.imp();
        while let Some(child) = imp.items.first_child() {
            imp.items.remove(&child);
        }
        for item in items {
            imp.items.append(item);
        }
    }

    pub fn set_active(&self, index: Option<usize>) {
        if self.imp().active.replace(index) != index {
            self.queue_allocate();
        }
    }

    pub fn set_sheen(&self, value: f32) {
        self.imp().sheen.set(value);
        self.queue_draw();
    }

    /// The item under `x`, or the nearest one when `x` falls between items.
    pub fn item_at(&self, x: f64) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (i, item) in children(&self.imp().items).enumerate() {
            let Some(b) = item.compute_bounds(self) else {
                continue;
            };
            let (left, right) = (f64::from(b.x()), f64::from(b.x() + b.width()));
            let distance = (left - x).max(x - right).max(0.0);
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some((i, distance));
            }
        }
        best.map(|(i, _)| i)
    }
}

fn children(parent: &gtk::Box) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(parent.first_child(), |w| w.next_sibling())
}
