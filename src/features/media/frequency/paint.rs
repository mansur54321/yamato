//! Frame coordinates use a 1000-unit-wide version of the print. Small GSK
//! primitives preserve subpixel movement without copying wallpaper pixels.

use gtk::{
    gdk,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
};

use super::motion::Music;

pub(super) type At = (f32, f32);

pub(super) fn rgba(color: u32, alpha: f32) -> gdk::RGBA {
    let channel = |shift: u32| ((color >> shift) & 255) as f32 / 255.;
    gdk::RGBA::new(channel(16), channel(8), channel(0), alpha.clamp(0., 1.))
}

pub(super) fn glow(snap: &gtk::Snapshot, (x, y): At, (w, h): At, color: u32, alpha: f32) {
    if alpha < 0.004 || w <= 0. || h <= 0. {
        return;
    }
    let stop = |at, k| gsk::ColorStop::new(at, rgba(color, alpha * k));
    snap.append_radial_gradient(
        &Rect::new(x - w, y - h, 2. * w, 2. * h),
        &Point::new(x, y),
        w,
        h,
        0.,
        1.,
        &[stop(0., 1.), stop(0.19, 0.78), stop(0.48, 0.34), stop(0.78, 0.075), stop(1., 0.)],
    );
}

pub(super) struct Frame<'a> {
    pub snap: &'a gtk::Snapshot,
    pub m: Music,
    pub t: f32,
    pub h: f32,
    pub ink: Option<&'a gdk::MemoryTexture>,
    pub levels: &'a [f32; super::BANDS],
}

// Stateless seeds give every particle a permanent lane, depth and speed.
pub(super) fn seed(i: u32) -> f32 {
    let n = i.wrapping_add(281).wrapping_mul(0x9e3779b9);
    let n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    ((n ^ (n >> 15)) >> 8) as f32 / 16_777_216.
}

pub(super) fn wave(angle: f32) -> f32 {
    0.5 + angle.sin() * 0.5
}

pub(super) fn along(a: At, b: At, t: f32) -> At {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

impl Frame<'_> {
    /// Restrict reflected light to a specific pigment in the original print.
    pub fn masked(&self, draw: impl FnOnce()) {
        let Some(ink) = self.ink else { return };
        self.snap.push_mask(gsk::MaskMode::Alpha);
        self.snap.append_texture(ink, &Rect::new(0., 0., 1000., self.h));
        self.snap.pop();
        draw();
        self.snap.pop();
    }

    pub fn bin(&self, i: usize, n: usize) -> f32 {
        let peak = self.levels[super::cava::bins(i, n)].iter().copied().fold(0., f32::max);
        (peak / 193.).min(1.).sqrt()
    }

    pub fn clock(&self) -> f32 {
        self.t + self.m.drift
    }
    pub fn low(&self) -> f32 {
        self.m.bass * 0.54 + self.m.beat * 0.46
    }
    pub fn air(&self) -> f32 {
        self.m.high * 0.72 + self.m.mid * 0.28
    }

    pub fn haze(&self, at: At, radius: At, color: u32, k: f32) {
        glow(self.snap, at, radius, color, k);
    }

    pub fn dot(&self, at: At, r: f32, color: u32, k: f32) {
        glow(self.snap, at, (r, r), color, k);
    }

    pub fn spark(&self, at: At, r: f32, color: u32, k: f32) {
        self.dot(at, r, color, k * 0.44);
        self.haze(at, (r * 0.87, r * 0.065), color, k * 0.78);
        self.haze(at, (r * 0.068, r * 0.72), color, k * 0.78);
        self.dot(at, r * 0.21, 0xffffff, k);
    }

    pub fn streak(&self, a: At, b: At, radius: f32, color: u32, alpha: f32) {
        if alpha <= 0.005 {
            return;
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let r = dx.hypot(dy) * 0.5;
        self.snap.save();
        self.snap.translate(&Point::new(a.0, a.1));
        self.snap.rotate(dy.atan2(dx).to_degrees());
        self.haze((r, 0.), (r, radius), color, alpha);
        self.snap.restore();
    }

    // Fade the two ends of each flight. Delays stagger successive trails.
    pub fn trail(&self, a: At, b: At, phase: f32, length: f32, color: u32, alpha: f32) {
        let t = phase.rem_euclid(1.);
        let k = (t * (1. - t) * 7.).min(1.) * alpha;
        let head = along(a, b, t);
        self.streak(along(a, b, (t - length).max(0.)), head, 1.35, color, k);
        self.dot(head, 4.1, color, 0.66 * k);
    }

    pub fn stars(&self, spots: &[At], size: f32, color: u32) {
        for (i, &at) in spots.iter().enumerate() {
            let a = seed(i as u32);
            let v = wave(self.clock() * (0.85 + 1.2 * a) + i as f32 * 2.39).powi(4);
            let k = (0.16 + 0.66 * v) * (0.69 + 0.45 * self.air()) + 0.22 * self.m.mid;
            self.spark(at, size * (0.52 + 0.53 * a + 0.38 * self.air()), color, k);
        }
    }

    pub fn ring(&self, at: At, radii: At, color: u32, k: f32) {
        let (w, h) = radii;
        if w < 0.8 || h < 0.58 || k < 0.012 {
            return;
        }
        self.snap.save();
        self.snap.translate(&Point::new(at.0, at.1));
        self.snap.scale(1., h / w);
        let circle = gsk::RoundedRect::from_rect(Rect::new(-w, -w, w * 2., w * 2.), w);
        let width = (w * 0.46 / h).min(w * 0.45);
        let col = |v| rgba(color, k * v);
        self.snap.append_border(&circle, &[width; 4], &[col(0.53), col(0.16), col(1.), col(0.26)]);
        self.snap.restore();
    }

    // Independent glints along a reflection. The far end has smaller ripples.
    pub fn water(&self, at: At, size: At, color: u32, strength: f32) {
        for i in 0..22 {
            let d = seed(i);
            let phase = self.clock() * (0.72 + seed(i + 18) * 0.8) + i as f32;
            let k = 0.13 + 0.82 * wave(phase * 1.57).powi(3);
            let x = at.0 + size.0 * ((seed(i + 42) - 0.5) * (0.74 + d) + 0.13 * phase.sin());
            let y = at.1 + size.1 * d + (phase * 1.2).cos() * (1. + d);
            let width = size.0 * (0.08 + 0.31 * seed(i + 60)) * (0.46 + d);
            self.haze((x, y), (width, 0.62 + d * 0.97), color, strength * k);
        }
    }

    // Lanes never get reseeded as the frame rate changes.
    pub fn rain(&self, lane: (f32, f32), slant: f32, count: u32, color: u32) {
        for i in 0..count {
            let d = seed(i + 90);
            let v = (seed(i + 73) + self.clock() * (0.29 + 0.69 * d)).fract();
            let x = lane.0 + (lane.1 - lane.0) * seed(i) + slant * (v - 0.5);
            let y = v * self.h;
            let l = 6. + 23. * d * d;
            self.streak(
                (x, y),
                (x + slant * l / self.h, y + l),
                0.43 + 0.9 * d,
                color,
                (0.11 + 0.23 * d + 0.2 * self.air()) * (4. * v * (1. - v)),
            );
        }
    }

    pub fn embers(&self, from: At, size: At, n: u32, color: u32) {
        for i in 0..n {
            let depth = seed(i + 53);
            let time = self.clock() * (0.067 + 0.15 * depth) + seed(i + 119);
            let v = time.fract();
            let x = from.0 + size.0 * (seed(i) - 0.5) + 18. * (time * 9. + i as f32).sin();
            let y = from.1 - size.1 * v;
            let k = (v * (1. - v) * 4.).powi(2) * (0.41 + self.air() * 0.45 + self.low() * 0.37);
            let r = 0.8 + depth * 2.6;
            self.dot((x, y), r * 3.7, color, k * 0.28);
            self.dot((x, y), r, color, k);
        }
    }

    pub fn leaves(&self, from: At, spread: At, fall: At, color: u32, n: u32) {
        for i in 0..n {
            let depth = seed(i + 63);
            let t = self.clock() * (0.041 + 0.059 * depth) + seed(i + 74);
            let a = t * 13. + i as f32 * 2.5;
            let f = t.fract();
            let x = from.0 + spread.0 * seed(i) + fall.0 * f + 16. * a.sin();
            let y = from.1 + spread.1 * seed(i + 90) + fall.1 * f + 6. * (a * 2.).cos();
            let k = (5. * f * (1. - f)).min(1.) * (0.58 + 0.29 * depth + 0.22 * self.m.mid);
            let r = 2.2 + 4.55 * depth;
            self.snap.save();
            self.snap.translate(&Point::new(x, y));
            self.snap.rotate(37. * a.sin() + if fall.0 < 0. { 138. } else { 28. });
            let h = r * (0.09 + 0.42 * (a * 1.25).cos().abs());
            let leaf = gsk::RoundedRect::from_rect(Rect::new(-r, -h, 2. * r, 2. * h), h);
            self.snap.push_rounded_clip(&leaf);
            self.snap.append_linear_gradient(
                &Rect::new(-r, -h, 2. * r, 2. * h),
                &Point::new(-r, 0.),
                &Point::new(r, h),
                &[
                    gsk::ColorStop::new(0., rgba(color, k)),
                    gsk::ColorStop::new(0.58, rgba(color, k)),
                    gsk::ColorStop::new(1., rgba(0xfff6db, k * 0.78)),
                ],
            );
            self.snap.pop();
            self.snap.restore();
        }
    }
}
