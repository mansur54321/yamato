//! Layout stays fixed while the cover prints move. Only the visible prints
//! are composited, and reversing direction keeps the spring's velocity.

use std::cell::{OnceCell, RefCell};

use gtk::{glib, graphene, prelude::*, subclass::prelude::*};

use crate::anim::{Anim, Motion};

const WIDTH: i32 = 374;
const HEIGHT: i32 = 218;
const STEP: f32 = 274.;
const STRIP: f32 = 858.;

fn scale_at(distance: f32) -> f32 {
    let near = (1. - distance.abs()).clamp(0., 1.);
    0.77 + 0.23 * near * near * (3. - 2. * near)
}

struct Pose {
    x: f32,
    y: f32,
    angle: f32,
    scale: f32,
}

impl Pose {
    fn at(offset: f32) -> Self {
        let d = offset.clamp(-1.24, 1.24);
        Self { x: STEP * d, y: 28. * d * d - 9., angle: d * 7., scale: scale_at(offset) }
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        let (x, y) = (x - self.x, y - self.y);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        (x * cos + y * sin).abs() < WIDTH as f32 * self.scale / 2.
            && (y * cos - x * sin).abs() < HEIGHT as f32 * self.scale / 2.
    }
}

fn distance(index: usize, position: f64, count: usize) -> f32 {
    let count = count as f64;
    let delta = (index as f64 - position).rem_euclid(count);
    if delta > count / 2. { (delta - count) as f32 } else { delta as f32 }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Carousel {
        pub covers: RefCell<Vec<gtk::Widget>>,
        pub motion: OnceCell<Anim>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Carousel {
        const NAME: &'static str = "YamatoStyleCarousel";
        type Type = super::Carousel;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Carousel {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            let motion = Anim::new(&*obj, 0., Motion::Panel);
            let weak = obj.downgrade();
            motion.connect_update(move |_| {
                if let Some(obj) = weak.upgrade() {
                    obj.queue_draw();
                }
            });
            self.motion.get_or_init(|| motion);
        }

        fn dispose(&self) {
            for cover in self.covers.take() {
                cover.unparent();
            }
        }
    }

    impl WidgetImpl for Carousel {
        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            for cover in self.covers.borrow().iter() {
                cover.allocate(WIDTH, HEIGHT, -1, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, height) = (obj.width() as f32, obj.height() as f32);
            let ratio = obj.ratio();
            let position = self.motion.get().unwrap().value();
            let covers = self.covers.borrow();
            let mut visible = Vec::with_capacity(4);
            for (i, cover) in covers.iter().enumerate() {
                let offset = distance(i, position, covers.len());
                if offset.abs() < 1.65 {
                    visible.push((offset, cover));
                }
            }
            visible.sort_unstable_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
            for (offset, cover) in visible {
                let away = offset.abs();
                let pose = Pose::at(offset);
                let scale = ratio * pose.scale;
                let opacity = (1. - 0.13 * away.min(1.)) * ((1.65 - away) / 0.65).min(1.);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(
                    width * 0.5 + pose.x * ratio, height * 0.5 + pose.y * ratio
                ));
                snapshot.rotate(pose.angle);
                snapshot.scale(scale, scale);
                snapshot.translate(&graphene::Point::new(-(WIDTH as f32) * 0.5, -(HEIGHT as f32) * 0.5));
                if opacity < 0.999 {
                    snapshot.push_opacity(opacity as f64);
                }
                obj.snapshot_child(cover, snapshot);
                let speed = self.motion.get().unwrap().velocity() as f32;
                if crate::anim::motion().highlight && speed.abs() > 0.02 {
                    let rim = gtk::graphene::Rect::new(0., 0., WIDTH as f32, HEIGHT as f32);
                    let t = (speed.abs() / 9.).min(1.) * 0.24;
                    let at = WIDTH as f32 * (0.5 - offset * speed.signum() * 0.53);
                    let white = |a| gtk::gdk::RGBA::new(0.87, 0.98, 1., a);
                    snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(rim, 24.));
                    snapshot.append_linear_gradient(
                        &rim,
                        &graphene::Point::new(at - 95., 0.),
                        &graphene::Point::new(at + 95., 45.),
                        &[
                            gtk::gsk::ColorStop::new(0., white(0.)),
                            gtk::gsk::ColorStop::new(0.5, white(t)),
                            gtk::gsk::ColorStop::new(1., white(0.)),
                        ],
                    );
                    snapshot.pop();
                }
                if opacity < 0.999 {
                    snapshot.pop();
                }
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct Carousel(ObjectSubclass<imp::Carousel>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Carousel {
    fn ratio(&self) -> f32 {
        self.width() as f32 / STRIP
    }

    pub fn set_width(&self, width: i32) {
        self.set_size_request(width, (width as f32 * 263.0 / STRIP).ceil() as i32);
    }

    pub fn set_covers(&self, children: Vec<gtk::Widget>) {
        for old in self.imp().covers.take() {
            old.unparent();
        }
        for child in &children {
            child.set_can_target(false);
            child.set_parent(self);
        }
        self.imp().covers.replace(children);
        self.queue_resize();
    }

    pub fn select(&self, index: usize, animate: bool) {
        let motion = self.imp().motion.get().unwrap();
        let covers = self.imp().covers.borrow();
        for (i, cover) in covers.iter().enumerate() {
            crate::features::power::set_class(cover, "chosen", i == index);
        }
        if animate && !covers.is_empty() {
            let old = motion.target();
            motion.animate_to(old + distance(index, old, covers.len()) as f64);
        } else {
            motion.jump(index as f64);
        }
    }

    pub fn position(&self) -> f64 {
        self.imp().motion.get().unwrap().value()
    }

    pub fn drag_position(&self, start: f64, dx: f64) -> f64 {
        start - dx / (STEP * self.ratio()).max(1.) as f64
    }

    pub fn follow(&self, position: f64) {
        self.imp().motion.get().unwrap().jump(position);
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let ratio = self.ratio();
        let position = self.imp().motion.get()?.value();
        let n = self.imp().covers.borrow().len();
        let x = (x as f32 - self.width() as f32 * 0.5) / ratio;
        let y = (y as f32 - self.height() as f32 * 0.5) / ratio;
        (0..n)
            .filter_map(|i| {
                let offset = distance(i, position, n);
                (offset.abs() < 1.65 && Pose::at(offset).contains(x, y))
                    .then_some((i, offset.abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_corners_use_the_same_geometry_for_hit_testing() {
        let p = Pose::at(1.);
        let (sin, cos) = p.angle.to_radians().sin_cos();
        let inside = |x: f32, y: f32| p.contains(p.x + p.scale * (cos * x - sin * y), p.y + p.scale * (sin * x + cos * y));
        assert!(inside(184., 106.));
        assert!(!inside(190., 105.));
        assert!(!inside(179., 112.));
    }

    #[test]
    fn wraps_without_sweeping_through_all_themes() {
        assert_eq!(distance(0, 10., 11), 1.);
        assert_eq!(distance(10, 0., 11), -1.);
        assert_eq!(distance(10, -1.5, 11), 0.5);
        assert_eq!(distance(0, 11., 11), 0.);
        assert_eq!(distance(0, -200., 1), 0.);
    }
}
