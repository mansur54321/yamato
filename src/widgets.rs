//! Custom widgets that draw straight into GSK render nodes. Animating them never
//! triggers a relayout: only transforms, clips and colours change per frame.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reveal {
    /// Slides down out of the top edge (drawers under the bar).
    #[default]
    Down,
    /// Slides up out of the bottom edge.
    Up,
    /// Opens from a horizontal line through the middle, like a blade cut.
    Slit,
    /// Fades in while growing slightly.
    Fade,
    /// Slides in from the left edge (left sidebar).
    Left,
    /// Slides in from the right edge (right sidebar).
    Right,
}

struct Geometry {
    clip: graphene::Rect,
    dx: f32,
    dy: f32,
    scale: f32,
    opacity: f32,
}

mod reveal_imp {
    use super::*;

    #[derive(Default)]
    pub struct RevealBin {
        pub child: RefCell<Option<gtk::Widget>>,
        pub progress: Cell<f64>,
        pub mode: Cell<Reveal>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RevealBin {
        const NAME: &'static str = "YamatoRevealBin";
        type Type = super::RevealBin;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("reveal");
        }
    }

    impl ObjectImpl for RevealBin {
        fn constructed(&self) {
            self.parent_constructed();
            self.progress.set(1.0);
        }

        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for RevealBin {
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
            self.obj().draw(snapshot);
        }
    }
}

glib::wrapper! {
    /// Shows its child through a reveal transition driven by `progress` (0 hidden,
    /// 1 shown; spring overshoot past 1 is allowed). Layout is unaffected.
    pub struct RevealBin(ObjectSubclass<reveal_imp::RevealBin>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl RevealBin {
    pub fn new(mode: Reveal, child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().mode.set(mode);
        child.set_parent(&obj);
        *obj.imp().child.borrow_mut() = Some(child.clone().upcast());
        obj
    }

    pub fn progress(&self) -> f64 {
        self.imp().progress.get()
    }

    pub fn set_progress(&self, progress: f64) {
        if self.imp().progress.replace(progress) != progress {
            self.queue_draw();
        }
    }

    pub fn set_mode(&self, mode: Reveal) {
        if self.imp().mode.replace(mode) != mode {
            self.queue_draw();
        }
    }

    fn geometry(&self) -> Option<(Geometry, graphene::Rect)> {
        let child = self.imp().child.borrow().clone()?;
        let card = child.compute_bounds(self)?;
        let p = self.progress() as f32;
        let (w, h) = (self.width() as f32, self.height() as f32);
        if p <= 0.001 || w <= 0.0 || h <= 0.0 {
            return None;
        }
        let full = graphene::Rect::new(0.0, 0.0, w, h);
        let g = match self.imp().mode.get() {
            Reveal::Down => Geometry {
                clip: full,
                dx: 0.0,
                dy: -(1.0 - p) * (card.y() + card.height()),
                scale: 1.0,
                opacity: (p * 3.0).min(1.0),
            },
            Reveal::Up => Geometry {
                clip: full,
                dx: 0.0,
                dy: (1.0 - p) * (h - card.y()),
                scale: 1.0,
                opacity: (p * 3.0).min(1.0),
            },
            Reveal::Slit => {
                let half = card.height() / 2.0 * p.min(1.0);
                let mid = card.y() + card.height() / 2.0;
                Geometry {
                    clip: graphene::Rect::new(0.0, mid - half, w, half * 2.0),
                    dx: 0.0,
                    dy: 0.0,
                    scale: 1.0,
                    opacity: 1.0,
                }
            }
            Reveal::Fade => Geometry {
                clip: full,
                dx: 0.0,
                dy: 0.0,
                scale: 0.94 + 0.06 * p,
                opacity: p.min(1.0),
            },
            Reveal::Left => Geometry {
                clip: full,
                dx: -(1.0 - p) * (card.x() + card.width()),
                dy: 0.0,
                scale: 1.0,
                opacity: (p * 3.0).min(1.0),
            },
            Reveal::Right => Geometry {
                clip: full,
                dx: (1.0 - p) * (w - card.x()),
                dy: 0.0,
                scale: 1.0,
                opacity: (p * 3.0).min(1.0),
            },
        };
        Some((g, card))
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let Some(child) = self.imp().child.borrow().clone() else {
            return;
        };
        let Some((g, card)) = self.geometry() else {
            return;
        };
        snapshot.push_clip(&g.clip);
        let fade = g.opacity < 0.999;
        if fade {
            snapshot.push_opacity(g.opacity as f64);
        }
        snapshot.save();
        snapshot.translate(&graphene::Point::new(g.dx, g.dy));
        if (g.scale - 1.0).abs() > 1e-4 {
            let c = graphene::Point::new(card.x() + card.width() / 2.0, card.y() + card.height() / 2.0);
            snapshot.translate(&c);
            snapshot.scale(g.scale, g.scale);
            snapshot.translate(&graphene::Point::new(-c.x(), -c.y()));
        }
        self.snapshot_child(&child, snapshot);
        snapshot.restore();
        if fade {
            snapshot.pop();
        }
        snapshot.pop();
    }
}

mod meter_imp {
    use super::*;

    #[derive(Default)]
    pub struct Meter {
        pub fraction: Cell<f64>,
        pub anim: OnceCell<Anim>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Meter {
        const NAME: &'static str = "YamatoMeter";
        type Type = super::Meter;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("meter");
        }
    }

    impl ObjectImpl for Meter {}

    impl WidgetImpl for Meter {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let color = obj.color();
            let track = gtk::gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * 0.22);
            let full = graphene::Rect::new(0.0, 0.0, w, h);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(full, h / 2.0));
            snapshot.append_color(&track, &full);
            let f = self.fraction.get().clamp(0.0, 1.0) as f32;
            if f > 0.0 {
                snapshot.append_color(&color, &graphene::Rect::new(0.0, 0.0, w * f, h));
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    /// A thin horizontal gauge; its CSS `color` is the fill, the track is derived.
    /// Size comes from CSS `min-width` / `min-height`.
    pub struct Meter(ObjectSubclass<meter_imp::Meter>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn fraction(&self) -> f64 {
        self.imp().fraction.get()
    }

    /// Springs towards `fraction` (jumps while unmapped).
    pub fn animate_to(&self, fraction: f64) {
        self.anim().animate_to(fraction);
    }

    pub fn set_fraction(&self, fraction: f64) {
        self.anim().jump(fraction);
    }

    fn anim(&self) -> &Anim {
        self.imp().anim.get_or_init(|| {
            let anim = Anim::new(self, self.fraction(), Motion::Quick);
            let weak = self.downgrade();
            anim.connect_update(move |v| {
                if let Some(meter) = weak.upgrade() {
                    meter.imp().fraction.set(v);
                    meter.queue_draw();
                }
            });
            anim
        })
    }
}
