//! Local time of day and the current condition drive the small panorama.
//! It settles after the panel opens, so an idle forecast has no timer.

use super::landscape::{self, Season};
use crate::anim::{Anim, Motion};
use gtk::{
    gdk::RGBA,
    glib,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
    subclass::prelude::*,
};
use std::cell::{Cell, OnceCell, RefCell};

pub(super) fn rgb(hex: u32, alpha: f32) -> RGBA {
    let c = |n: u32| (n & 255) as f32 / 255.;
    RGBA::new(c(hex >> 16), c(hex >> 8), c(hex), alpha)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sky {
        pub(super) sky: Cell<(u8, bool, Season)>,
        pub(super) preview: Cell<Option<Season>>,
        pub(super) landscape: RefCell<Option<gsk::RenderNode>>,
        pub reveal: OnceCell<Anim>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Sky {
        const NAME: &'static str = "YamatoForecastSky";
        type Type = super::Sky;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Sky {}

    impl WidgetImpl for Sky {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.landscape.take();
            self.parent_size_allocate(width, height, baseline);
        }

        fn snapshot(&self, snap: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w < 1. || h < 1. {
                return;
            }
            let (code, day, season) = self.sky.get();
            let season = self.preview.get().unwrap_or(season);
            let t = self.reveal.get().map_or(1., |a| a.value().clamp(0., 1.) as f32);
            let sky = Rect::new(0., 0., w, h);
            let wet = matches!(code, 51..=67 | 71..=77 | 80..=82 | 85 | 86 | 95..=99);
            let snow = matches!(code, 71..=77 | 85..=86);
            let fog = matches!(code, 45 | 48);
            let (zenith, horizon, glow) = season.sky(day);
            let scale = (h / 140.).min(w / 318.);
            let x = w - 109. * scale + 13. * (1. - t);
            let y = h * (0.46 - 0.18 * t) - (w - 340.).clamp(0., 255.) * 0.038;
            let r = h * 0.117;
            snap.append_linear_gradient(
                &sky,
                &Point::new(x, 0.),
                &Point::new(x, h * 0.74),
                &[gsk::ColorStop::new(0., rgb(zenith, 1.)), gsk::ColorStop::new(1., rgb(horizon, 1.))],
            );
            let ball = |x: f32, y: f32, r: f32, color: RGBA| {
                let r = r.max(0.3);
                let bounds = Rect::new(x - r, y - r, r * 2., r * 2.);
                snap.push_rounded_clip(&gsk::RoundedRect::from_rect(bounds, r));
                snap.append_color(&color, &bounds);
                snap.pop();
            };
            if !day && code <= 2 {
                for i in 1..42 {
                    let sx = w * (0.19 + (i * 73 % 101) as f32 * 0.008);
                    let sy = h * (0.04 + (i * 13 % 73) as f32 * 0.007);
                    if (sx - x).hypot(sy - y) > r * 1.4 {
                        ball(sx, sy, if i % 5 == 0 { 1.05 } else { 0.69 }, rgb(0xe3f9ff, 0.88));
                    }
                }
            }
            let halo = r * 3.8;
            snap.append_radial_gradient(
                &sky,
                &Point::new(x, y),
                halo,
                halo,
                0.,
                1.,
                &[
                    gsk::ColorStop::new(0., rgb(glow, 0.67)),
                    gsk::ColorStop::new(0.43, rgb(glow, 0.18)),
                    gsk::ColorStop::new(1., rgb(glow, 0.)),
                ],
            );
            if code < 3 {
                if !day {
                    snap.push_mask(gsk::MaskMode::InvertedAlpha);
                    ball(x + r * 0.46, y - r * 0.28, r * 0.93, rgb(0, 1.));
                    snap.pop();
                }
                ball(x, y, r, rgb(if day { 0xfff6bd } else { 0xf3fbff }, 1.));
                if !day {
                    snap.pop();
                }
            }
            if code > 0 && !fog {
                let cx = x - r * (if code < 3 { 0.9 } else { 0.1 }) + 18. * (1. - t);
                let cy = y + if code < 3 { r * 0.7 } else { 0. };
                let cloud = rgb(if day { 0xfffafe } else { 0xb9c9e5 }, 1.);
                for (dx, dy, size) in [(-1., 0., 0.54), (0., -0.32, 0.86), (0.85, -0.08, 0.62)] {
                    ball(cx + dx * r, cy + dy * r, r * size, cloud);
                }
                snap.append_color(&cloud, &Rect::new(cx - r, cy, 1.85 * r, 0.53 * r));
                if code >= 95 {
                    thread_local! {
                        static BOLT: OnceCell<gsk::Path> = const { OnceCell::new() };
                    }
                    snap.save();
                    snap.translate(&Point::new(cx, cy));
                    BOLT.with(|cell| {
                        let path = cell.get_or_init(|| {
                            gsk::Path::parse("M0 1L-8 15H-2L-6 28L10 10H4L9 1Z").unwrap()
                        });
                        snap.append_fill(path, gsk::FillRule::Winding, &rgb(0xffe267, 1.));
                    });
                    snap.restore();
                }
            }
            if wet || code == 3 || fog {
                snap.append_color(&rgb(if day { 0x39536b } else { 0x19233c }, if wet { 0.32 } else { 0.18 }), &sky);
            }
            let mut layer = self.landscape.borrow_mut();
            let node = layer.get_or_insert_with(|| landscape::draw(w, h, season, day, wet));
            snap.save();
            snap.translate(&Point::new(0., 10. * (1. - t)));
            snap.append_node(node);
            snap.restore();
            if fog {
                for i in 0..4 {
                    let y = h * (0.34 + i as f32 * 0.128);
                    snap.append_linear_gradient(
                        &Rect::new(0., y, w, 9.),
                        &Point::new(0., y),
                        &Point::new(0., y + 9.),
                        &[gsk::ColorStop::new(0., rgb(0xe0eafd, 0.48)), gsk::ColorStop::new(1., rgb(0xe0eafd, 0.))],
                    );
                }
            }
            if wet {
                let mut drops = crate::features::winter::Rng(0x9f37_9135_ccaa_b4bd);
                for i in 0..(if snow { 52 } else { 37 }) {
                    let x = w * (0.36 + drops.next() * 0.64);
                    let y = h * (0.36 + drops.next() * 0.64) - (1. - t) * (12. + (i % 5) as f32 * 5.);
                    if snow {
                        ball(x, y, 0.9 + (i % 4) as f32 * 0.32, rgb(0xffffff, 0.93));
                    } else {
                        snap.save();
                        snap.translate(&Point::new(x, y));
                        snap.rotate(20.);
                        snap.append_color(&rgb(0xd1edff, 0.72), &Rect::new(0., 0., 1.3, 4. + (i % 4) as f32));
                        snap.restore();
                    }
                }
            } else if matches!(season, Season::Spring | Season::Autumn) {
                let color = if season == Season::Spring { 0xffdae1 } else { 0xffaf4b };
                for (i, (dx, dy)) in
                    [(124., 80.), (83., 57.), (106., 88.), (33., 97.), (72., 86.), (110., 69.)].into_iter().enumerate()
                {
                    snap.save();
                    snap.translate(&Point::new(
                        w - dx * scale + 26. * (1. - t),
                        h - (140. - dy) * scale - 15. * (1. - t),
                    ));
                    snap.rotate(33. * i as f32 + 140. * t);
                    snap.scale(1., 0.48);
                    ball(0., 0., 2.9, rgb(color, 0.94));
                    snap.restore();
                }
            }
            // Keep the lettering legible on both the narrow card and the wider preview.
            snap.append_linear_gradient(
                &sky,
                &Point::new(0., 0.),
                &Point::new(w.min(357.) * 0.7, 0.),
                &[
                    gsk::ColorStop::new(0., rgb(0x07132b, 0.76)),
                    gsk::ColorStop::new(0.44, rgb(0x081732, 0.55)),
                    gsk::ColorStop::new(1., rgb(0x081732, 0.)),
                ],
            );
            snap.append_linear_gradient(
                &sky,
                &Point::new(0., h * 0.55),
                &Point::new(0., h),
                &[gsk::ColorStop::new(0., rgb(0x051024, 0.)), gsk::ColorStop::new(1., rgb(0x051024, 0.76))],
            );
        }
    }
}

glib::wrapper! {
    pub struct Sky(ObjectSubclass<imp::Sky>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl Sky {
    pub fn new() -> Self {
        let sky: Self = glib::Object::new();
        let anim = Anim::new(&sky, 1., Motion::Calm);
        let weak = sky.downgrade();
        anim.connect_update(move |_| {
            if let Some(sky) = weak.upgrade() {
                sky.queue_draw();
            }
        });
        sky.imp().reveal.get_or_init(|| anim.clone());
        sky.connect_map(move |_| {
            anim.jump(0.);
            anim.animate_to(1.);
        });
        sky.connect_unmap(|sky| {
            sky.imp().landscape.take();
        });
        sky
    }

    pub(super) fn set_sky(&self, code: u8, day: bool, season: Season) {
        if self.imp().sky.replace((code, day, season)) != (code, day, season) {
            self.imp().landscape.take();
            self.queue_draw();
        }
    }

    pub(super) fn season_picker(&self) -> gtk::Box {
        let row = gtk::Box::builder().spacing(4).css_classes(["wx-seasons"]).build();
        row.append(&gtk::Label::builder().label(t!("Preview")).xalign(0.).hexpand(true).build());
        let mut first = None;
        for (label, selected) in [
            (t!("Now"), None),
            (t!("Winter"), Some(Season::Winter)),
            (t!("Spring"), Some(Season::Spring)),
            (t!("Summer"), Some(Season::Summer)),
            (t!("Autumn"), Some(Season::Autumn)),
        ] {
            let b = gtk::ToggleButton::builder().label(label).build();
            if let Some(group) = first.as_ref() {
                b.set_group(Some(group));
            } else {
                b.set_active(true);
                first = Some(b.clone());
                let default = b.downgrade();
                row.connect_unmap(move |_| {
                    if let Some(b) = default.upgrade() {
                        b.set_active(true);
                    }
                });
            }
            let weak = self.downgrade();
            b.connect_toggled(move |b| {
                let Some(sky) = weak.upgrade().filter(|_| b.is_active()) else { return };
                let imp = sky.imp();
                imp.preview.set(selected);
                imp.landscape.take();
                if let Some(anim) = imp.reveal.get().filter(|_| sky.is_mapped()) {
                    anim.jump(0.);
                    anim.animate_to(1.);
                }
                sky.queue_draw();
            });
            crate::util::set_pointer(&b);
            row.append(&b);
        }
        row
    }
}
