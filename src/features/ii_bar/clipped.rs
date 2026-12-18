//! ii's clipped progress widgets: a filled ring (ClippedFilledCircularProgress) or a
//! pill (ClippedProgressBar) whose child is punched out of the fill, and the
//! spark-symbolic glyph. The fill is the widget's CSS `color`, the track the same
//! at half alpha, as in ii.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

/// assets/icons/spark-symbolic.svg from quickshell ii, viewBox 0 0 380.95 380.95.
const SPARK: &str = "m 190.47617,352.20814 v 0 0 C 177.81956,268.68717 112.26524,203.13276 28.744252,190.4762 v 0 0 C 112.26524,177.81957 177.81956,112.26522 190.47617,28.744235 v 0 0 c 12.65659,83.520985 78.2109,149.075335 161.73196,161.731965 v 0 0 c -83.52106,12.65656 -149.07537,78.21097 -161.73196,161.73194 z";
const SPARK_BOX: f32 = 380.952_4;

thread_local! {
    static SPARK_PATH: OnceCell<Option<gsk::Path>> = const { OnceCell::new() };
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Clipped {
        pub child: RefCell<Option<gtk::Widget>>,
        pub fraction: Cell<f64>,
        pub anim: OnceCell<Anim>,
        pub pill: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clipped {
        const NAME: &'static str = "YamatoIiClipped";
        type Type = super::Clipped;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("clipped");
        }
    }

    impl ObjectImpl for Clipped {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Clipped {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match self.child.borrow().as_ref() {
                Some(child) => {
                    let (min, nat, _, _) = child.measure(orientation, for_size);
                    (min, nat, -1, -1)
                }
                None => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.child.borrow().as_ref() {
                child.allocate(width, height, baseline, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let color = obj.color();
            let track = gtk::gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * 0.5);
            let f = self.fraction.get().clamp(0.0, 1.0) as f32;
            let full = graphene::Rect::new(0.0, 0.0, w, h);

            snapshot.push_mask(gsk::MaskMode::InvertedAlpha);
            if let Some(child) = self.child.borrow().as_ref() {
                obj.snapshot_child(child, snapshot);
            }
            snapshot.pop();

            let radius = if self.pill.get() && crate::widgets::square_corners() {
                0.0
            } else {
                w.min(h) / 2.0
            };
            if radius > 0.0 {
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(full, radius));
            }
            snapshot.append_color(&track, &full);
            if self.pill.get() {
                if f > 0.0 {
                    snapshot.append_color(&color, &graphene::Rect::new(0.0, 0.0, w * f, h));
                }
            } else if f >= 0.999 {
                snapshot.append_color(&color, &full);
            } else if f > 0.0 {
                // A pie from 12 o'clock clockwise; ii keeps 0.5px off the edge.
                let (cx, cy) = (w / 2.0, h / 2.0);
                let r = w.min(h) / 2.0 - 0.5;
                let a = f * std::f32::consts::TAU;
                let path = gsk::PathBuilder::new();
                path.move_to(cx, cy);
                path.line_to(cx, cy - r);
                path.svg_arc_to(r, r, 0.0, f > 0.5, true, cx + r * a.sin(), cy - r * a.cos());
                path.close();
                snapshot.append_fill(&path.to_path(), gsk::FillRule::Winding, &color);
            }
            if radius > 0.0 {
                snapshot.pop();
            }

            snapshot.pop();
        }
    }

    #[derive(Default)]
    pub struct Spark;

    #[glib::object_subclass]
    impl ObjectSubclass for Spark {
        const NAME: &'static str = "YamatoIiSpark";
        type Type = super::Spark;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("spark");
        }
    }

    impl ObjectImpl for Spark {}

    impl WidgetImpl for Spark {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let side = obj.width().min(obj.height()) as f32;
            let path = super::SPARK_PATH.with(|cell| {
                cell.get_or_init(|| gsk::Path::parse(SPARK).ok()).clone()
            });
            let Some(path) = path else { return };
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                (obj.width() as f32 - side) / 2.0,
                (obj.height() as f32 - side) / 2.0,
            ));
            snapshot.scale(side / SPARK_BOX, side / SPARK_BOX);
            snapshot.append_fill(&path, gsk::FillRule::Winding, &obj.color());
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct Clipped(ObjectSubclass<imp::Clipped>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Clipped {
    /// A ring of `size` px with `child` (an icon) cut out of it.
    pub fn ring(size: i32, child: &impl IsA<gtk::Widget>) -> Self {
        Self::build(size, size, false, child)
    }

    /// A pill of `width`×`height` px with `child` (text) cut out of it.
    pub fn pill(width: i32, height: i32, child: &impl IsA<gtk::Widget>) -> Self {
        Self::build(width, height, true, child)
    }

    fn build(width: i32, height: i32, pill: bool, child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        obj.set_size_request(width, height);
        obj.set_valign(gtk::Align::Center);
        obj.set_halign(gtk::Align::Center);
        obj.imp().pill.set(pill);
        child.set_parent(&obj);
        obj.imp().child.replace(Some(child.clone().upcast()));
        obj
    }

    pub fn set_fraction(&self, fraction: f64) {
        let fraction = (fraction.clamp(0.0, 1.0) * 200.0).round() / 200.0;
        let imp = self.imp();
        if imp.anim.get().is_none() && (imp.fraction.get() - fraction).abs() <= 0.005 {
            return;
        }
        let anim = imp.anim.get_or_init(|| {
            let anim = Anim::new(self, imp.fraction.get(), Motion::Quick).with_epsilon(0.004);
            let weak = self.downgrade();
            let last = Cell::new((imp.fraction.get() * 200.0).round() as i32);
            anim.connect_update(move |v| {
                let q = (v * 200.0).round() as i32;
                if last.replace(q) != q
                    && let Some(c) = weak.upgrade()
                {
                    c.imp().fraction.set(v);
                    c.queue_draw();
                }
            });
            anim
        });
        if (anim.target() - fraction).abs() > 0.004 {
            anim.animate_to(fraction);
        }
    }
}

glib::wrapper! {
    /// ii's top-left `spark-symbolic` icon, filled with the CSS `color`.
    pub struct Spark(ObjectSubclass<imp::Spark>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Spark {
    pub fn new(size: i32) -> Self {
        let obj: Self = glib::Object::new();
        obj.set_size_request(size, size);
        obj
    }
}
