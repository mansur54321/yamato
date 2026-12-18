//! The same jacket slides over a record in the compact and expanded views.
//! The room reflection stays fixed. The foil on the rim turns with the label.

use std::cell::{Cell, OnceCell, RefCell};

use crate::anim::{self, Anim, Motion};
use gtk::{
    gdk, glib,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
    subclass::prelude::*,
};

fn circle(radius: f32) -> (Rect, gsk::RoundedRect) {
    let rect = Rect::new(100. - radius, 100. - radius, 2. * radius, 2. * radius);
    (rect, gsk::RoundedRect::from_rect(rect, radius))
}

fn pressing() -> gsk::RenderNode {
    let snap = gtk::Snapshot::new();
    let center = Point::new(100., 100.);
    let ring = |radius: f32, w, c| snap.append_border(&circle(radius).1, &[w; 4], &[c; 4]);
    let black = gdk::RGBA::new(0.025, 0.033, 0.048, 1.);
    let grey = gdk::RGBA::new(0.135, 0.154, 0.177, 1.);
    let shine = gdk::RGBA::new(0.33, 0.36, 0.39, 1.);
    let (rect, clip) = circle(99.);
    let stops = [
        (0., black),
        (0.14, grey),
        (0.18, shine),
        (0.20, grey),
        (0.25, black),
        (0.41, grey),
        (0.5, black),
        (0.62, grey),
        (0.68, shine),
        (0.70, grey),
        (0.77, black),
        (0.93, grey),
        (1., black),
    ]
    .map(|(t, c)| gsk::ColorStop::new(t, c));
    snap.push_rounded_clip(&clip);
    snap.append_conic_gradient(&rect, &center, 40., &stops);
    snap.pop();
    ring(99., 1.5, gdk::RGBA::new(0.95, 1., 1., 0.42));
    ring(97., 2., black);
    for r in (44..95).step_by(4) {
        ring(r as f32, 1.3, gdk::RGBA::new(0., 0., 0., 0.54));
        ring(r as f32 - 1.5, 0.8, gdk::RGBA::new(0.93, 0.98, 1., 0.13));
    }
    ring(43., 3., black);
    snap.to_node().expect("vinyl grooves")
}

// Only a 39 px crescent peeks out from a 190 px sleeve. Keep each gap
// shorter than its visible arc, with a different engraving on each quarter.
fn foil() -> gsk::RenderNode {
    let snap = gtk::Snapshot::new();
    let center = Point::new(0., 0.);
    let marks = |r: f32, width, degrees: &[f32], color| {
        let circle = gsk::PathBuilder::new();
        circle.add_circle(&center, r);
        let stroke = gsk::Stroke::new(width);
        stroke.set_dash(&degrees.iter().map(|d| d.to_radians() * r).collect::<Vec<_>>());
        snap.append_stroke(&circle.to_path(), &stroke, &color);
    };
    marks(
        92.,
        2.1,
        &[10., 3., 2., 71., 6., 81., 15., 3., 3., 72., 4., 3., 6., 81.],
        gdk::RGBA::new(0.89, 1., 1., 0.88),
    );
    marks(86., 1.2, &[23., 60., 16., 80., 9., 80., 22., 70.], gdk::RGBA::new(0.76, 0.94, 1., 0.6));
    snap.to_node().expect("vinyl foil")
}

thread_local! {
    static PRESSING: gsk::RenderNode = pressing();
    static FOIL: gsk::RenderNode = foil();
}

fn disc(snap: &gtk::Snapshot, color: gdk::RGBA, angle: f32, covered: bool) {
    let center = Point::new(100., 100.);
    let black = gdk::RGBA::new(0.025, 0.033, 0.048, 1.);
    let ring = |radius: f32, w, c| snap.append_border(&circle(radius).1, &[w; 4], &[c; 4]);
    PRESSING.with(|node| snap.append_node(node));
    let tint = |a| gdk::RGBA::new(color.red(), color.green(), color.blue(), a);
    ring(86., 0.9, tint(0.4));
    let (grooves, clip) = circle(95.);
    let stops = [
        (0., 0.),
        (0.075, 0.24),
        (0.085, 0.),
        (0.27, 0.),
        (0.31, 0.11),
        (0.32, 0.),
        (0.45, 0.),
        (0.55, 0.19),
        (0.56, 0.),
        (0.75, 0.),
        (0.81, 0.16),
        (0.82, 0.),
        (1., 0.),
    ]
    .map(|(t, a)| gsk::ColorStop::new(t, tint(a)));
    snap.push_rounded_clip(&clip);
    snap.append_conic_gradient(&grooves, &center, angle + 67., &stops);
    snap.pop();
    snap.save();
    snap.translate(&center);
    snap.rotate(angle);
    FOIL.with(|node| snap.append_node(node));
    snap.restore();
    if covered {
        return;
    }
    let (label, clip) = circle(39.);
    snap.push_rounded_clip(&clip);
    snap.append_color(&color, &label);
    snap.save();
    snap.translate(&center);
    snap.rotate(angle);
    snap.append_color(&gdk::RGBA::new(0.96, 0.99, 1., 0.47), &Rect::new(-40., -40., 80., 28.));
    snap.append_color(&gdk::RGBA::new(0.1, 0.08, 0.16, 0.24), &Rect::new(-40., 11., 80., 30.));
    snap.append_color(&black, &Rect::new(-41., 11., 82., 1.8));
    for (i, len) in [10., 5., 11., 7., 12., 6., 9., 4., 8.].into_iter().enumerate() {
        snap.append_color(&black, &Rect::new(-13. + 3. * i as f32, 16., 1.85, len));
    }
    snap.restore();
    snap.pop();
    ring(37., 1.3, gdk::RGBA::new(0., 0., 0., 0.24));
    ring(10., 2., gdk::RGBA::new(0., 0., 0., 0.45));
    ring(6., 5.5, black);
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Vinyl {
        pub jacket: OnceCell<gtk::Widget>,
        pub loaded: Cell<bool>,
        pub playing: Cell<bool>,
        pub slide: OnceCell<Anim>,
        pub spin: Cell<f32>,
        pub ticker: RefCell<Option<gtk::TickCallbackId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Vinyl {
        const NAME: &'static str = "YamatoVinyl";
        type Type = super::Vinyl;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Vinyl {
        fn dispose(&self) {
            if let Some(child) = self.jacket.get().filter(|w| w.parent().is_some()) {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Vinyl {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.jacket.get() {
                let side = width.min(height);
                child.allocate(side, side, baseline, None);
            }
        }

        fn snapshot(&self, snap: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let side = w.min(h);
            if side < 1. {
                return;
            }
            let slide = self.slide.get().map_or(0., |a| a.value().clamp(0., 1.) as f32);
            let spread = if self.loaded.get() { 0.32 + 0.68 * slide } else { 0. };
            let offset = (w - side) / 2.;
            let y = (h - side) / 2.;
            snap.save();
            snap.translate(&Point::new(offset * (1. + spread), y));
            snap.scale(side / 200., side / 200.);
            let covered = self.loaded.get() && spread * (w - side) <= side * 0.3;
            disc(snap, obj.color(), self.spin.get(), covered);
            snap.restore();
            if self.loaded.get()
                && let Some(child) = self.jacket.get()
            {
                let rect = Rect::new(0., 0., side, side);
                let clip = gsk::RoundedRect::from_rect(rect, (side * 0.105).min(16.));
                snap.save();
                snap.translate(&Point::new(offset * (1. - spread), y));
                snap.push_rounded_clip(&clip);
                obj.snapshot_child(child, snap);
                snap.pop();
                snap.append_border(&clip, &[1.; 4], &[gdk::RGBA::new(1., 1., 1., 0.18); 4]);
                snap.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct Vinyl(ObjectSubclass<imp::Vinyl>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Vinyl {
    pub fn new(jacket: &impl IsA<gtk::Widget>) -> Self {
        let vinyl: Self = glib::Object::new();
        vinyl.set_can_target(false);
        vinyl.add_css_class("vinyl");
        jacket.set_parent(&vinyl);
        vinyl.imp().jacket.get_or_init(|| jacket.clone().upcast());
        let slide = Anim::new(&vinyl, 0., Motion::Calm);
        let weak = vinyl.downgrade();
        slide.connect_update(move |_| {
            if let Some(v) = weak.upgrade() {
                v.queue_draw();
            }
        });
        vinyl.imp().slide.get_or_init(|| slide);
        let weak = vinyl.downgrade();
        anim::watch_enabled(&vinyl, move |_| {
            if let Some(v) = weak.upgrade().filter(|v| v.is_mapped()) {
                v.sync();
            }
        });
        vinyl.connect_map(|v| v.sync());
        vinyl.connect_unmap(|v| {
            if let Some(id) = v.imp().ticker.take() {
                id.remove();
            }
        });
        vinyl
    }

    pub fn set_loaded(&self, loaded: bool) {
        if self.imp().loaded.replace(loaded) != loaded {
            self.queue_draw();
        }
    }

    pub fn set_playing(&self, playing: bool) {
        if self.imp().playing.replace(playing) != playing {
            self.sync();
        }
    }

    fn sync(&self) {
        let imp = self.imp();
        let playing = imp.playing.get();
        if let Some(anim) = imp.slide.get() {
            anim.animate_to(if playing { 1. } else { 0. });
        }
        // Only the open player runs continuously. The small jacket moves on
        // transport changes and costs no frames while hidden behind a window.
        if !playing || !self.is_mapped() || !self.has_css_class("full") || !anim::motion().enabled {
            if let Some(id) = imp.ticker.take() {
                id.remove();
            }
            return;
        }
        if imp.ticker.borrow().is_some() {
            return;
        }
        let previous = Cell::new(glib::monotonic_time());
        let tick = self.add_tick_callback(move |vinyl, clock| {
            let now = clock.frame_time();
            let seconds = (now - previous.replace(now)).clamp(0, 100_000) as f32 / 1e6;
            let a = &vinyl.imp().spin;
            a.set((a.get() + seconds * 200.) % 360.);
            vinyl.queue_draw();
            glib::ControlFlow::Continue
        });
        imp.ticker.replace(Some(tick));
    }
}
