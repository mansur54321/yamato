//! A shallow tilt about the neck. The eye, face and ear share a rigid
//! transform. The fringe can lag behind, and the neckline stays pinned.

use super::{blink, breath, paint::At, wind};
use gtk::{gdk, glib, graphene::Rect, gsk::Transform, prelude::*};

pub(super) const LEFT: usize = 2610;
pub(super) const RIGHT: usize = 3848;
pub(super) const TOP: usize = 200;
pub(super) const CHIN: usize = 1152;
const BASE: usize = 1245;

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) angle: f32,
    pub(super) rise: f32,
    pub(super) time: f32,
    lag: f32,
}

fn angle(t: f32) -> f32 {
    // Follow the eyes with a small delay. A change of focus takes the
    // gaze a fraction of a second, the head about three times as long.
    let attention = (1..=8).map(|n| blink::gaze(t - 0.069 * n as f32)).sum::<f32>() / 8.;
    0.0064 * (attention - 0.41) + 0.0036 * (0.73 * t + 0.23).sin() + 0.0019 * (1.34 * t - 0.2).sin()
}

impl Pose {
    pub(super) fn new(t: f32) -> Self {
        let lean = angle(t);
        Self {
            angle: lean,
            rise: 0.38 * (breath::lift(t - 0.22) - 3.) + 0.55 * (0.62 * t).sin(),
            lag: (angle(t - 0.24) - lean) * 916.,
            time: t,
        }
    }

    pub(super) fn apply(self, snap: &gtk::Snapshot) {
        let a = self.angle;
        snap.transform(Some(&Transform::new().matrix_2d(1., a, -a, 1., 1220. * a, -3156. * a - self.rise)));
    }

    pub(super) fn offset(self, x: f32, y: f32) -> At {
        let anchor = ((BASE as f32 - y) / (BASE - CHIN) as f32).clamp(0., 1.);
        let mut dx = self.angle * (1220. - y);
        let dy = self.angle * (x - 3156.) - self.rise;
        if x < 2832. && (674.0..996.).contains(&y) {
            let u = (y - 674.) / 322.;
            let weight = ((2832. - x) / 111.).min(1.) * (std::f32::consts::PI * u).sin().powi(2);
            dx += weight
                * (self.lag + 6.2 * (self.time * 1.62 - 2.6 * u).sin() + 2.8 * (self.time * 2.77 - 4.1 * u).sin());
        }
        (dx * anchor, dy * anchor)
    }
}

// Stars inside the plate remain fixed on the sky. The nearest one is
// only a few pixels from the fringe at the far end of a tilt.
pub(super) const STARS: [(usize, usize); 4] = [(2808, 964), (2784, 1076), (3376, 1142), (3348, 1190)];
pub(super) struct Head<T> {
    pub(super) stars: [T; 4],
    pub(super) mouth: T,
    pub(super) plate: T,
    pub(super) patches: Vec<Patch<T>>,
}

// Only the two flexible regions have a mesh. Each triangle has three
// shared joints and two extra texels of bleed around its painted edge.
pub(super) struct Patch<T> {
    pub(super) rect: [usize; 4],
    pub(super) lower: bool,
    pub(super) image: T,
}

fn bounds(y: usize) -> (usize, usize) {
    let left = wind::line(
        y,
        &[
            (200, 3212),
            (256, 3161),
            (285, 3142),
            (335, 3142),
            (403, 3050),
            (436, 2995),
            (475, 2900),
            (542, 2770),
            (668, 2670),
            (748, 2628),
            (910, 2641),
            (1042, 2705),
            (1091, 2705),
        ],
    );
    let right =
        wind::line(y, &[(200, 3342), (292, 3526), (395, 3521), (418, 3548), (474, 3670), (695, 3690), (844, 3790)]);
    (if y >= 1095 { wind::cheek_edge(y) - 2 } else { left }, if y >= 843 { wind::loop_edge(y) + 2 } else { right })
}

impl Head<glib::Bytes> {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Self {
        let w = RIGHT - LEFT;
        let mut data = vec![0; w * (BASE - TOP + 3) * 4];
        for y in TOP..BASE + 3 {
            let (start, end) = bounds(y);
            for x in start..end {
                let [r, g, b] = rgb(x, y);
                let off = ((y - TOP) * w + x - LEFT) * 4;
                data[off..off + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        let stars = STARS.map(|(x, y)| {
            let mut star = Vec::with_capacity(11 * 11 * 4);
            for row in y - 5..=y + 5 {
                let off = ((row - TOP) * w + x - 5 - LEFT) * 4;
                let [r, g, b] = rgb(x + 6, row);
                for px in data[off..off + 44].as_chunks_mut::<4>().0 {
                    star.extend_from_slice(px);
                    px.copy_from_slice(&[r, g, b, 255]);
                }
            }
            glib::Bytes::from_owned(star)
        });
        // Keep a few pixels of cheek around the line, up to the strand
        // that crosses the chin. The left end of the mouth stays pinned.
        let mut mouth = vec![0; 56 * 24 * 4];
        for y in 1088..1112 {
            for x in 2900..(4054 - y).min(2956) {
                let k = 4 * ((y - 1088) * 56 + x - 2900);
                let [r, g, b] = rgb(x, y);
                mouth[k..k + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        let mouth = glib::Bytes::from_owned(mouth);
        let mut patches = Vec::new();
        for (xs, ys) in [
            (&[LEFT, 2700, 2755, 2795, 2832][..], &[674, 769, 872, 933, 996][..]),
            (&[LEFT, 2852, 3020, 3260, 3540, RIGHT][..], &[CHIN, 1204, BASE][..]),
        ] {
            for row in ys.windows(2) {
                for col in xs.windows(2) {
                    let (x, y, dx, dy) = (col[0], row[0], col[1] - col[0], row[1] - row[0]);
                    for lower in [false, true] {
                        let stride = dx + 3;
                        let mut buf = vec![0; 4 * stride * (dy + 3)];
                        for j in 0..dy + 3 {
                            for i in 0..(dx + 3).min(RIGHT - x) {
                                let dist = (i as isize * dy as isize + j as isize * dx as isize) - (dx * dy) as isize;
                                if (if lower { -dist } else { dist }) > (2 * (dx + dy)) as isize {
                                    continue;
                                }
                                let from = ((y + j - TOP) * w + x + i - LEFT) * 4;
                                let to = (j * stride + i) * 4;
                                buf[to..to + 4].copy_from_slice(&data[from..from + 4]);
                            }
                        }
                        patches.push(Patch { rect: [x, y, dx, dy], lower, image: glib::Bytes::from_owned(buf) });
                    }
                }
            }
        }
        for y in 676..994 {
            let off = (y - TOP) * w * 4;
            data[off..off + (2830 - LEFT) * 4].fill(0);
        }
        data.truncate(w * (CHIN - TOP + 3) * 4);
        Self { stars, mouth, plate: glib::Bytes::from_owned(data), patches }
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Head<gdk::Texture> {
        let texture = |w: usize, b: &glib::Bytes| {
            gdk::MemoryTexture::new(
                w as i32,
                (b.len() / (w * 4)) as i32,
                gdk::MemoryFormat::R8g8b8a8Premultiplied,
                b,
                w * 4,
            )
            .upcast()
        };
        Head {
            mouth: texture(56, &self.mouth),
            stars: self.stars.map(|pixels| texture(11, &pixels)),
            plate: texture(RIGHT - LEFT, &self.plate),
            patches: self
                .patches
                .into_iter()
                .map(|p| Patch { rect: p.rect, lower: p.lower, image: texture(p.rect[2] + 3, &p.image) })
                .collect(),
        }
    }
}

pub(super) fn smile(t: f32) -> f32 {
    let t = t.rem_euclid(34.9);
    for (at, length, strength) in [(2.26, 4.13, 1.), (21.16, 3.85, 0.73)] {
        let u = (t - at) / length;
        if (0.0..1.).contains(&u) {
            return (std::f32::consts::PI * u).sin().powi(2) * strength;
        }
    }
    0.
}

#[allow(dead_code)]
impl Head<gdk::Texture> {
    pub(super) fn paint(&self, snap: &gtk::Snapshot, pose: Pose) {
        snap.save();
        pose.apply(snap);
        snap.append_texture(
            &self.plate,
            &Rect::new(LEFT as f32, TOP as f32, (RIGHT - LEFT) as f32, (CHIN - TOP + 3) as f32),
        );
        let k = smile(pose.time);
        if k > 0.001 {
            snap.transform(Some(&Transform::new().matrix_2d(1. + 0.012 * k, -0.055 * k, 0., 1., 2900., 1088.)));
            snap.append_texture(&self.mouth, &Rect::new(0., 0., 56., 24.));
        }
        snap.restore();
        for p in &self.patches {
            let [x, y, w, h] = p.rect.map(|v| v as f32);
            let b = pose.offset(x + w, y);
            let c = pose.offset(x, y + h);
            // The two triangles share the diagonal B–C. The lower
            // triangle's implied origin follows from B+C-D.
            let a = if p.lower {
                let d = pose.offset(x + w, y + h);
                (b.0 + c.0 - d.0, b.1 + c.1 - d.1)
            } else {
                pose.offset(x, y)
            };
            let m = Transform::new().matrix_2d(
                1. + (b.0 - a.0) / w,
                (b.1 - a.1) / w,
                (c.0 - a.0) / h,
                1. + (c.1 - a.1) / h,
                x + a.0,
                y + a.1,
            );
            snap.save();
            snap.transform(Some(&m));
            snap.append_texture(&p.image, &Rect::new(0., 0., w + 3., h + 3.));
            snap.restore();
        }
        for (star, (x, y)) in self.stars.iter().zip(STARS) {
            snap.append_texture(star, &Rect::new((x - 5) as f32, (y - 5) as f32, 11., 11.));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nod_preserves_eye_to_ear_distance_and_never_moves_the_collar() {
        let eye = (2932., 968.);
        let ear = (3256., 903.);
        let distance = |a: At, b: At| (a.0 - b.0).hypot(a.1 - b.1);
        let mut previous = None;
        for i in 0..7000 {
            let t = i as f32 / 200.;
            let pose = Pose::new(t);
            let place = |(x, y): At| {
                let (a, b) = pose.offset(x, y);
                (x + a, y + b)
            };
            assert_eq!(place((3218., 1245.)), (3218., 1245.));
            assert!((distance(place(ear), place(eye)) - distance(ear, eye)).abs() < 0.03);
            assert!((0.0..=1.).contains(&smile(t)));
            let tip = place((3258., 230.));
            if let Some(last) = previous {
                assert!(distance(tip, last) < 0.13);
            }
            previous = Some(tip);
        }
    }

    #[test]
    fn all_head_tiles_are_in_bounds_and_the_star_plane_keeps_its_source_pixels() {
        let head = Head::read(|x, y| {
            assert!((LEFT..RIGHT).contains(&x) && (TOP..=BASE + 2).contains(&y));
            [x as u8, y as u8, 0]
        });
        for (tile, (x, y)) in head.stars.iter().zip(STARS) {
            assert_eq!(&tile[240..244], &[x as u8, y as u8, 0, 255]);
        }
        assert_eq!(head.plate.len(), (RIGHT - LEFT) * (CHIN - TOP + 3) * 4);
        for p in head.patches {
            let [_, _, w, h] = p.rect;
            assert_eq!(p.image.len(), (w + 3) * (h + 3) * 4);
        }
    }
}
