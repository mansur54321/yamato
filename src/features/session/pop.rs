//! A bin that draws its child scaled about its centre; `pop()` springs it from a
//! smaller size back to full size without touching layout.

use std::cell::{OnceCell, RefCell};

use gtk::{glib, graphene, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PopBin {
        pub child: RefCell<Option<gtk::Widget>>,
        pub anim: OnceCell<Anim>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PopBin {
        const NAME: &'static str = "YamatoPopBin";
        type Type = super::PopBin;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("pop");
        }
    }

    impl ObjectImpl for PopBin {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PopBin {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            self.child
                .borrow()
                .as_ref()
                .map_or(gtk::SizeRequestMode::ConstantSize, |c| c.request_mode())
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match self.child.borrow().as_ref() {
                Some(child) if child.should_layout() => child.measure(orientation, for_size),
                _ => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.child.borrow().as_ref()
                && child.should_layout()
            {
                child.allocate(width, height, baseline, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let scale = self.anim.get().map_or(1.0, Anim::value) as f32;
            if (scale - 1.0).abs() < 1e-4 {
                obj.snapshot_child(&child, snapshot);
                return;
            }
            let c = graphene::Point::new(obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
            snapshot.save();
            snapshot.translate(&c);
            snapshot.scale(scale, scale);
            snapshot.translate(&graphene::Point::new(-c.x(), -c.y()));
            obj.snapshot_child(&child, snapshot);
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct PopBin(ObjectSubclass<imp::PopBin>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PopBin {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        child.set_parent(&obj);
        *obj.imp().child.borrow_mut() = Some(child.clone().upcast());
        obj
    }

    pub fn pop(&self) {
        let anim = self.imp().anim.get_or_init(|| {
            let anim = Anim::new(self, 1.0, Motion::Pop);
            let weak = self.downgrade();
            anim.connect_update(move |_| {
                if let Some(bin) = weak.upgrade() {
                    bin.queue_draw();
                }
            });
            anim
        });
        anim.jump(0.7);
        anim.animate_to(1.0);
    }
}
