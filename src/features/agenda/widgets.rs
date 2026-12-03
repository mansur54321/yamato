//! Small render-only widgets: a bin that moves its child by transforms only, and a
//! mark filled with a data colour (a calendar's own colour).

use std::cell::{Cell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

mod motion_imp {
    use super::*;

    pub struct MotionBin {
        pub child: RefCell<Option<gtk::Widget>>,
        pub dx: Cell<f32>,
        pub scale: Cell<f32>,
        pub alpha: Cell<f32>,
    }

    impl Default for MotionBin {
        fn default() -> Self {
            Self { child: RefCell::new(None), dx: Cell::new(0.0), scale: Cell::new(1.0), alpha: Cell::new(1.0) }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MotionBin {
        const NAME: &'static str = "YamatoAgendaMotionBin";
        type Type = super::MotionBin;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("motionbin");
        }
    }

    impl ObjectImpl for MotionBin {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for MotionBin {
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
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let alpha = self.alpha.get().clamp(0.0, 1.0);
            if alpha <= 0.001 {
                return;
            }
            let obj = self.obj();
            let fade = alpha < 0.999;
            if fade {
                snapshot.push_opacity(f64::from(alpha));
            }
            snapshot.save();
            snapshot.translate(&graphene::Point::new(self.dx.get(), 0.0));
            let scale = self.scale.get();
            if (scale - 1.0).abs() > 1e-4 {
                let c = graphene::Point::new(obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
                snapshot.translate(&c);
                snapshot.scale(scale, scale);
                snapshot.translate(&graphene::Point::new(-c.x(), -c.y()));
            }
            obj.snapshot_child(&child, snapshot);
            snapshot.restore();
            if fade {
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    /// Draws its child shifted, scaled about its centre and faded. Layout is unaffected.
    pub struct MotionBin(ObjectSubclass<motion_imp::MotionBin>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MotionBin {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        child.set_parent(&obj);
        *obj.imp().child.borrow_mut() = Some(child.clone().upcast());
        obj
    }

    pub fn set_dx(&self, dx: f32) {
        if self.imp().dx.replace(dx) != dx {
            self.queue_draw();
        }
    }

    pub fn set_scale(&self, scale: f32) {
        if self.imp().scale.replace(scale) != scale {
            self.queue_draw();
        }
    }

    pub fn set_alpha(&self, alpha: f32) {
        if self.imp().alpha.replace(alpha) != alpha {
            self.queue_draw();
        }
    }
}

mod mark_imp {
    use super::*;

    #[derive(Default)]
    pub struct ColorMark {
        pub color: RefCell<Option<gdk::RGBA>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ColorMark {
        const NAME: &'static str = "YamatoAgendaColorMark";
        type Type = super::ColorMark;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("colormark");
        }
    }

    impl ObjectImpl for ColorMark {}

    impl WidgetImpl for ColorMark {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let color = self.color.borrow().unwrap_or_else(|| obj.color());
            let rect = graphene::Rect::new(0.0, 0.0, w, h);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, w.min(h) / 2.0));
            snapshot.append_color(&color, &rect);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    /// A small rounded mark in a data colour; without one it uses its CSS `color`.
    /// Size comes from CSS `min-width` / `min-height`.
    pub struct ColorMark(ObjectSubclass<mark_imp::ColorMark>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ColorMark {
    pub fn new(color: Option<gdk::RGBA>) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().color.borrow_mut() = color;
        obj
    }
}

/// Parses a data colour such as a calendar's `#9fe1e7`.
pub fn data_color(text: &str) -> Option<gdk::RGBA> {
    gdk::RGBA::parse(text).ok()
}

pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
