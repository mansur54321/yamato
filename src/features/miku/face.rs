//! The four cells share a baseline and a frame clock. Only the changed
//! digits turn, with the carry following the minute hand.

use std::cell::{Cell, OnceCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

// The ten outlines share a 76 × 104 square-shouldered grid.
const DIGITS: [&str; 10] = [
    "M35 0 H41 Q76 0 76 36 V68 Q76 104 41 104 H35 Q0 104 0 68 V36 Q0 0 35 0 Z
     M36 19 Q21 19 21 37 V67 Q21 85 36 85 H40 Q55 85 55 67 V37 Q55 19 40 19 Z",
    "M7 26 L38 2 H56 V84 H73 V102 H7 V84 H34 V30 L7 49 Z",
    "M1 34 Q1 0 36 0 H42 Q75 0 75 30 V33 Q75 53 53 62 L32 71 Q23 75 22 83 H75 V102 H1 V91
     Q1 66 23 56 L46 46 Q54 42 54 34 V31 Q54 19 41 19 H35 Q22 19 22 34 Z",
    "M1 30 Q2 0 36 0 H42 Q74 0 74 28 Q74 46 59 51 Q76 56 76 74 Q76 104 41 104 H35
     Q1 104 0 73 H21 Q22 86 36 86 H41 Q55 86 55 73 Q55 60 41 60 H26 V43 H41
     Q53 43 53 31 Q53 18 41 18 H35 Q23 18 22 30 Z",
    "M0 63 L36 2 H60 L25 61 H48 V40 L68 28 V61 H77 V80 H68 V102 H47 V80 H0 Z",
    "M6 2 H71 V21 H24 L23 41 Q29 35 43 35 Q76 35 76 67 V71 Q76 104 41 104 H35
     Q2 104 0 74 H21 Q23 86 36 86 H40 Q55 86 55 71 V68 Q55 53 40 53 H36 Q26 53 22 61 H2 Z",
    "M74 29 H53 Q52 18 39 18 H37 Q21 18 21 38 V45 Q28 36 44 36 Q76 36 76 68 V71
     Q76 104 40 104 H36 Q0 104 0 65 V40 Q0 0 37 0 H40 Q72 0 74 29 Z
     M21 69 Q21 86 38 86 H40 Q55 86 55 70 Q55 54 40 54 H37 Q21 54 21 69 Z",
    "M0 2 H76 V20 L38 102 H14 L53 21 H0 Z",
    "M36 0 H40 Q74 0 74 28 Q74 43 61 51 Q76 57 76 74 Q76 104 40 104 H36 Q0 104 0 74
     Q0 57 15 51 Q2 43 2 28 Q2 0 36 0 Z
     M36 18 Q23 18 23 30 Q23 43 36 43 H40 Q53 43 53 30 Q53 18 40 18 Z
     M36 60 Q21 60 21 73 Q21 86 36 86 H40 Q55 86 55 73 Q55 60 40 60 Z",
    "M2 75 H23 Q24 86 37 86 H39 Q55 86 55 66 V59 Q48 68 32 68 Q0 68 0 36 V33
     Q0 0 36 0 H40 Q76 0 76 39 V64 Q76 104 39 104 H36 Q4 104 2 75 Z
     M55 35 Q55 18 38 18 H36 Q21 18 21 34 Q21 50 36 50 H39 Q55 50 55 35 Z",
];

thread_local! {
    static GLYPHS: [gsk::Path; 10] = DIGITS.map(|d| gsk::Path::parse(d).expect("clock outline"));
}

fn parts(hour: u32, minute: u32) -> [usize; 4] {
    [hour / 10, hour % 10, minute / 10, minute % 10].map(|n| n as usize)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Face {
        pub time: Cell<Option<[usize; 4]>>,
        pub from: Cell<[usize; 4]>,
        pub turn: OnceCell<Anim>,
        pub hover: OnceCell<Anim>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Face {
        const NAME: &'static str = "YamatoClockFace";
        type Type = super::Face;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Face {}

    impl WidgetImpl for Face {
        fn snapshot(&self, snap: &gtk::Snapshot) {
            let widget = self.obj();
            let Some(to) = self.time.get() else { return };
            let from = self.from.get();
            let turn = self.turn.get().map_or(1., |a| a.value() as f32);
            let hover = self.hover.get().map_or(0., |a| a.value() as f32);
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            let scale = (w / 364.).min(h / 110.);
            if scale <= 0. {
                return;
            }
            let desk = widget.parent();
            let paper = desk.as_ref().is_some_and(|d| d.has_css_class("porcelain"));
            let hours =
                if paper { gdk::RGBA::new(0.063, 0.11, 0.21, 1.) } else { gdk::RGBA::new(0.965, 0.988, 1., 1.) };
            let minutes = widget.color();
            let pip = if desk.is_some_and(|d| d.has_css_class("frequency")) {
                gdk::RGBA::new(1., 0.83, 0.35, 1.)
            } else if paper {
                gdk::RGBA::new(0.77, 0.23, 0.44, 1.)
            } else {
                gdk::RGBA::new(1., 0.46, 0.61, 1.)
            };

            snap.save();
            snap.translate(&graphene::Point::new((w - 364. * scale) / 2., (h - 104. * scale) / 2.));
            snap.scale(scale, scale);
            snap.push_clip(&graphene::Rect::new(0., -3., 364., 110.));
            GLYPHS.with(|digits| {
                for (i, x) in [1., 84., 204., 287.].into_iter().enumerate() {
                    let color = if i < 2 { hours } else { minutes };
                    let delay = 0.066 * (3 - i) as f32;
                    let t = if from[i] == to[i] { 1. } else { ((turn - delay) / (1. - delay)).clamp(0., 1.02) };
                    let draw = |digit: usize, y: f32| {
                        let shape = &digits[digit];
                        snap.save();
                        snap.translate(&graphene::Point::new(x, y));
                        snap.translate(&graphene::Point::new(0., 1.5));
                        snap.append_fill(shape, gsk::FillRule::EvenOdd, &gdk::RGBA::new(0.01, 0.04, 0.08, 0.21));
                        snap.translate(&graphene::Point::new(0., -1.5));
                        snap.push_fill(shape, gsk::FillRule::EvenOdd);
                        let mut sheen = color;
                        let adjust = |v: f32| v + (1. - v) * if paper { 0.11 } else { 0.4 };
                        sheen.set_red(adjust(color.red()));
                        sheen.set_green(adjust(color.green()));
                        sheen.set_blue(adjust(color.blue()));
                        let stops = [gsk::ColorStop::new(0., sheen), gsk::ColorStop::new(0.84, color)];
                        snap.append_linear_gradient(
                            &graphene::Rect::new(0., 0., 77., 104.),
                            &graphene::Point::new(6., -2.),
                            &graphene::Point::new(66., 101.),
                            &stops,
                        );
                        snap.pop();
                        snap.restore();
                    };
                    if t < 1. {
                        draw(from[i], -112. * t);
                    }
                    draw(to[i], 112. * (1. - t));
                }
            });
            let lift = 1. - (turn * 2. - 1.).abs().min(1.);
            for dir in [-1., 1.] {
                snap.save();
                snap.translate(&graphene::Point::new(182., 52. + dir * (19. + hover * 3. - lift * 9.)));
                snap.rotate(14. + (hover + lift) * 31.);
                let rect = graphene::Rect::new(-7.6, -7.6, 15.2, 15.2);
                snap.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, 4.));
                snap.append_color(&pip, &rect);
                snap.pop();
                snap.restore();
            }
            snap.pop();
            snap.restore();
        }
    }
}

glib::wrapper! {
    pub struct Face(ObjectSubclass<imp::Face>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Face {
    pub fn new() -> Self {
        let face: Self = glib::Object::new();
        face.add_css_class("mi-face");
        face.set_hexpand(true);
        let redraw = |start, motion| {
            let anim = Anim::new(&face, start, motion);
            let weak = face.downgrade();
            anim.connect_update(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.queue_draw();
                }
            });
            anim
        };
        face.imp().turn.get_or_init(|| redraw(1., Motion::Calm));
        let hover = face.imp().hover.get_or_init(|| redraw(0., Motion::Quick)).clone();
        let pointer = gtk::EventControllerMotion::new();
        let inwards = hover.clone();
        pointer.connect_enter(move |_, _, _| inwards.animate_to(1.));
        pointer.connect_leave(move |_| hover.animate_to(0.));
        face.add_controller(pointer);
        face
    }

    pub fn set_time(&self, hour: u32, minute: u32) {
        let next = parts(hour, minute);
        let previous = self.imp().time.replace(Some(next));
        if previous == Some(next) {
            return;
        }
        self.update_property(&[gtk::accessible::Property::Label(&format!("{hour:02}:{minute:02}"))]);
        self.imp().from.set(previous.unwrap_or(next));
        if previous.is_some()
            && self.is_mapped()
            && let Some(turn) = self.imp().turn.get()
        {
            turn.jump(0.);
            turn.animate_to(1.);
        }
        self.queue_draw();
    }
}

#[test]
fn all_clock_rollovers_have_four_drawable_cells() {
    assert_eq!(parts(0, 1), [0, 0, 0, 1]);
    assert_eq!(parts(23, 59), [2, 3, 5, 9]);
    for h in 0..24 {
        for m in 0..60 {
            assert!(parts(h, m).iter().all(|&n| n < DIGITS.len()));
        }
    }
}
