//! The five interrupted circles on the Frequency print are separate rotors.
//! Recover the paint below their old positions once, in source coordinates.

use std::f32::consts::TAU;

use super::{motion::Music, paint::glow};
use gtk::{
    gdk, glib,
    graphene::{Point, Rect},
    prelude::*,
};

pub(super) struct Arc {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) radius: f32,
    pub(super) width: f32,
    start: f32,
    pub(super) sweep: f32,
    speed: f32,
    gear: f32,
}

// Angles are clockwise from +X. The ratios must repeat every 12 audio turns.
pub(super) const ARCS: [Arc; 5] = [
    Arc { x: 3255.5, y: 902.5, radius: 254., width: 23.6, start: 209.9, sweep: 166.8, speed: 26., gear: 0.5 },
    Arc { x: 3255.7, y: 907.4, radius: 214.5, width: 20., start: -11.7, sweep: 123.6, speed: -37., gear: -2. / 3. },
    Arc { x: 3258., y: 899.7, radius: 179.5, width: 16., start: 80.6, sweep: 147.5, speed: 45., gear: 0.75 },
    Arc { x: 3260.5, y: 908.5, radius: 76.5, width: 13., start: -148.2, sweep: 190.9, speed: -58., gear: -1. },
    Arc { x: 3260., y: 907., radius: 53., width: 11.6, start: 1., sweep: 232., speed: 73., gear: 1.25 },
];
pub(super) const PLATE: (usize, usize, usize) = (2984, 632, 550);

pub(super) struct Orbits<T> {
    pub(super) plate: T,
    pub(super) rings: [T; 5],
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

impl Arc {
    pub(super) fn angle(&self, t: f32, m: Music) -> f32 {
        self.start + (t * self.speed).rem_euclid(360.) + m.turns * (360. * self.gear)
    }

    pub(super) fn scale(&self, t: f32, tail: f32) -> (f32, f32) {
        if self.radius < 100. {
            return (1., 1.);
        }
        // The outer hoops float in slightly tilted planes in front of the
        // driver. Keep their projected edges apart even at maximum lift.
        let depth = (t * 0.82 + self.start.to_radians()).sin();
        let lift = 1. + 0.008 * depth + 0.014 * tail;
        let tilt = if self.radius < 200. { 0.902 } else { 0.88 };
        ((tilt + depth * 0.005) * lift, lift)
    }

    pub(super) fn span(&self) -> usize {
        (self.radius + self.width * 0.5 + 13.).ceil() as usize
    }

    // Angles where a hair outline enters and leaves the printed arc.
    // Interpolate *along* each strand, rather than across its two edges.
    fn correspondence(&self, theta: f32, p: f32) -> (f32, f32) {
        let guides: &[(f32, f32)] = if self.radius > 240. {
            &[
                (208., 208.),
                (210.3, 210.6),
                (212.1, 212.9),
                (215.6, 216.1),
                (218.4, 218.),
                (230., 230.),
                (251.2, 251.9),
                (252.9, 253.4),
                (276.8, 274.9),
                (279., 277.1),
                (308., 308.),
                (331.3, 361.6),
                (335.9, 365.),
                (352.6, 372.3),
                (358.3, 377.2),
                (377., 379.),
            ]
        } else if self.radius > 200. {
            &[
                (-13., -14.),
                (-1., 10.7),
                (1., 11.9),
                (15.2, 24.1),
                (16.55, 24.75),
                (33.5, 36.),
                (43.9, 48.2),
                (45., 49.2),
                (48.4, 53.1),
                (49.8, 54.),
                (51.8, 55.9),
                (53.2, 57.3),
                (57.55, 58.9),
                (60.4, 61.),
                (64.9, 66.1),
                (68.7, 67.35),
                (72., 75.4),
                (74., 77.),
                (80.3, 80.3),
                (81.8, 82.2),
                (84.6, 86.2),
                (85.3, 86.6),
                (87.25, 87.3),
                (111.6, 110.2),
                (115., 115.),
            ]
        } else {
            &[
                (79., 79.),
                (82., 80.7),
                (84., 82.3),
                (85.6, 84.3),
                (87.45, 87.7),
                (106.9, 109.4),
                (123.6, 125.45),
                (131.6, 129.9),
                (146., 146.),
                (167.2, 168.9),
                (172., 174.8),
                (177., 177.2),
                (181., 182.),
                (185.1, 183.3),
                (186.7, 191.6),
                (189., 193.9),
                (201.3, 205.4),
                (203.6, 207.9),
                (210., 211.6),
                (215.2, 212.9),
                (218.1, 216.4),
                (219., 217.5),
                (230., 230.),
            ]
        };
        let at = |(a, b): (f32, f32)| a + (b - a) * p;
        let i = guides.partition_point(|&pair| at(pair) < theta).clamp(1, guides.len() - 1);
        let a = guides[i - 1];
        let b = guides[i];
        let t = (theta - at(a)) / (at(b) - at(a));
        ((a.0 + (b.0 - a.0) * t).to_radians(), (a.1 + (b.1 - a.1) * t).to_radians())
    }

    fn sprite(&self) -> glib::Bytes {
        let extent = self.span();
        let d = 2 * extent;
        let mut pixels = vec![0u8; d * d * 4];
        let arc = self.sweep.to_radians();
        for (i, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i % d) as f32 + 0.5 - extent as f32;
            let y = (i / d) as f32 + 0.5 - extent as f32;
            let distance = (x.hypot(y) - self.radius).abs();
            if distance > self.width * 0.5 + 12. {
                continue;
            }
            let a = (y.atan2(x) + 0.5).rem_euclid(TAU) - 0.5;
            let end = (-a).max(a - arc) * self.radius;
            let edge = (distance - self.width * 0.5).max(end);
            let core = (0.5 - edge).clamp(0., 1.);
            let halo = 0.32 * (-edge.max(0.) * 0.32).exp();
            let t = (a / arc).clamp(0., 1.);
            let hot = (std::f32::consts::PI * t).sin().powi(2);
            let glint = ((t - 0.86) * 17.).powi(2);
            let color = mix([255, 200, 12], [255, 255, 207], (hot + 0.62 * (-glint).exp()).min(1.));
            let opacity = core * (0.98 - 0.12 * hot) + (1. - core) * halo;
            *px = [color[0], color[1], color[2], (opacity * 255.).round() as u8];
        }
        glib::Bytes::from_owned(pixels)
    }
}

impl Orbits<glib::Bytes> {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Self {
        let (l, t, d) = PLATE;
        let mut plate = vec![0u8; d * d * 4];
        // Replace the two engraved segments, retaining the raised centre,
        // lettering, rim and indicators. Reconstruct the driver's soft cone.
        for y in 810..1006 {
            for x in 3160..3360 {
                let r = (x as f32 + 0.5 - 3261.).hypot(y as f32 + 0.5 - 908.);
                if !(35.0..94.).contains(&r) {
                    continue;
                }
                let u = ((94. - r) / 59.).clamp(0., 1.);
                let c = mix([60, 58, 46], [121, 118, 98], u * u * (2.1 - 1.1 * u));
                let k = ((y - t) * d + (x - l)) * 4;
                let fade = ((r - 35.) / 7.).min((94. - r) / 6.).clamp(0., 1.);
                plate[k..k + 4].copy_from_slice(&[c[0], c[1], c[2], (fade * 255.) as u8]);
            }
        }
        for arc in &ARCS[..3] {
            let half = arc.width * 0.5 + 2.2;
            let padding = 3. / arc.radius;
            let r = (arc.radius + half + 1.).ceil() as usize;
            for y in arc.y as usize - r..=arc.y as usize + r {
                for x in arc.x as usize - r..=arc.x as usize + r {
                    let (u, v) = (x as f32 + 0.5 - arc.x, y as f32 + 0.5 - arc.y);
                    let len = u.hypot(v);
                    if (len - arc.radius).abs() > half {
                        continue;
                    }
                    let a = (v.atan2(u) - arc.start.to_radians() + padding).rem_euclid(TAU);
                    if a > arc.sweep.to_radians() + 2. * padding {
                        continue;
                    }
                    let sample = |rad: f32, angle: f32| {
                        let (s, c) = angle.sin_cos();
                        let (u, v) = (arc.x + c * rad - 0.5, arc.y + s * rad - 0.5);
                        let (x, y) = (u as usize, v as usize);
                        let row = |j| mix(rgb(x, j), rgb(x + 1, j), u.fract());
                        mix(row(y), row(y + 1), v.fract())
                    };
                    let p = (len - arc.radius + half) / (half * 2.);
                    let theta = (a - padding).to_degrees() + arc.start;
                    let (lo, hi) = arc.correspondence(theta, p);
                    let c = mix(sample(arc.radius - half - 0.5, lo), sample(arc.radius + half + 0.5, hi), p);
                    let k = ((y - t) * d + (x - l)) * 4;
                    plate[k..k + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        Self { plate: glib::Bytes::from_owned(plate), rings: std::array::from_fn(|i| ARCS[i].sprite()) }
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Orbits<gdk::Texture> {
        let sprite = |d: usize, data: &glib::Bytes| {
            gdk::MemoryTexture::new(d as i32, d as i32, gdk::MemoryFormat::R8g8b8a8, data, d * 4).upcast()
        };
        Orbits {
            plate: sprite(PLATE.2, &self.plate),
            rings: std::array::from_fn(|i| sprite(ARCS[i].span() * 2, &self.rings[i])),
        }
    }
}

#[allow(dead_code)]
impl Orbits<gdk::Texture> {
    pub(super) fn base(&self, s: &gtk::Snapshot) {
        let (l, t, d) = PLATE;
        s.append_texture(&self.plate, &Rect::new(l as f32, t as f32, d as f32, d as f32));
    }

    pub(super) fn paint(&self, snap: &gtk::Snapshot, t: f32, m: Music) {
        for (arc, texture) in ARCS.iter().zip(&self.rings) {
            let angle = arc.angle(t, m);
            let (sx, sy) = arc.scale(t, m.tail);
            let d = arc.span() as f32;
            snap.save();
            snap.translate(&Point::new(arc.x, arc.y));
            snap.scale(sx, sy);
            snap.rotate(angle);
            snap.append_texture(texture, &Rect::new(-d, -d, 2. * d, 2. * d));
            let a = arc.sweep.to_radians();
            let tip = (arc.radius * a.cos(), arc.radius * a.sin());
            let x = arc.x + sx * arc.radius * (angle.to_radians() + a).cos();
            let r = (arc.width * (0.89 + 0.84 * m.energy())).min((x - 3014.) / sx);
            glow(snap, tip, (r, r), 0xffd33d, 0.36 + 0.34 * m.mid);
            glow(snap, tip, (r * 0.38, r * 0.38), 0xffffd4, 0.49 + 0.45 * m.beat);
            snap.restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counter_rotation_preserves_the_phase_at_audio_wrap() {
        for (i, arc) in ARCS.iter().enumerate() {
            let idle = Music::default();
            let wrap = Music { turns: 12., ..idle };
            let delta = arc.angle(1., wrap) - arc.angle(1., idle);
            assert!(delta.to_radians().sin().abs() < 0.00002);
            assert_ne!(arc.angle(0., idle), arc.angle(1., idle));
            assert!(arc.speed * arc.gear > 0.);
            if i > 0 {
                assert!(arc.gear * ARCS[i - 1].gear < 0.);
            }
        }
    }
    #[test]
    fn the_hoops_clear_the_face_and_the_cup() {
        for step in 0..800 {
            for bass in [0., 1.] {
                let mut prev = (f32::MAX, f32::MAX);
                for a in &ARCS[..3] {
                    let (x, y) = a.scale(step as f32 * 0.01, bass);
                    let outer = a.radius + a.width * 0.5;
                    let inner = a.radius - a.width * 0.5;
                    assert!(a.x - x * outer > 3013.);
                    assert!(x * inner > 151.);
                    assert!(prev.0 > x * outer && prev.1 > y * outer);
                    prev = (x * inner, y * inner);
                }
            }
        }
    }
}
