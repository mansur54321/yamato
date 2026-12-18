//! Animate the tail in front of the equalizer. Lift the cel from the sky
//! once, and pose a chain of small texture strips on the display clock.
//! Neighbouring strips share both of their joint positions.

use gtk::{gdk, glib, graphene::Rect, gsk::Transform, prelude::*};

use super::{DEPTH, H, TOP};

pub(super) const TOP_EDGE: usize = 630;
pub(super) const STEP: usize = 72;
// Adjacent strips share a short continuation of the source. This keeps
// bilinear filtering away from a transparent texture edge at each joint.
pub(super) const WIDTH: usize = STEP + 6;
const BONES: usize = 37;
pub(super) const ROOT: usize = STEP * BONES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Lock {
    Main = 0,
    Tip = 1,
    Loop = 2,
    Curl = 3,
    Wisp = 4,
    Bridge = 5,
    Lower = 6,
}

impl Lock {
    pub(super) fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Main),
            1 => Some(Self::Tip),
            2 => Some(Self::Loop),
            3 => Some(Self::Curl),
            4 => Some(Self::Wisp),
            5 => Some(Self::Bridge),
            6 => Some(Self::Lower),
            _ => None,
        }
    }
}

pub(super) struct Strip<T> {
    pub(super) lock: Lock,
    pub(super) joint: usize,
    pub(super) top: usize,
    pub(super) height: usize,
    pub(super) image: T,
}

pub(super) struct Wind<T> {
    pub(super) sky: T,
    pub(super) strips: Vec<Strip<T>>,
    pub(super) fringe: [Fringe<T>; 2],
}

fn ramp(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Trace the gaps between the locks. Wherever two locks meet, their
// independent displacement has already decayed to zero.
pub(super) fn line(x: usize, points: &[(usize, usize)]) -> usize {
    let first = points[0];
    let i = points.partition_point(|p| p.0 < x);
    if i == 0 {
        return first.1;
    }
    let (a, u) = points[i - 1];
    let Some(&(b, v)) = points.get(i) else { return u };
    ((b - x) * u + (x - a) * v) / (b - a)
}

fn strand(x: usize, y: usize) -> Lock {
    if x < 720 && y < 1206 {
        return Lock::Loop;
    }
    if x < 648 && y < line(x, &[(0, 1512), (222, 1492), (400, 1370), (648, 1318)]) {
        return Lock::Tip;
    }
    if (792..1152).contains(&x) && y < 2010 && y > line(x, &[(792, 1840), (936, 1699), (1080, 1629), (1152, 1606)]) {
        return Lock::Wisp;
    }
    if (432..1656).contains(&x)
        && y > line(
            x,
            &[
                (432, 1850),
                (492, 1745),
                (552, 1624),
                (620, 1568),
                (690, 1557),
                (712, 1560),
                (760, 1521),
                (830, 1470),
                (1200, 1462),
                (1450, 1518),
                (1656, 1549),
            ],
        )
    {
        return Lock::Curl;
    }
    if x >= 1656
        && y < line(
            x,
            &[(1656, 931), (1750, 982), (1900, 1060), (2088, 1170), (2318, 1297), (2478, 1375), (2664, 1462)],
        )
    {
        return Lock::Bridge;
    }
    if x >= 1728 && y > line(x, &[(1728, 1642), (1920, 1698), (2100, 1746), (2290, 1798), (2450, 1822), (2664, 1859)]) {
        return Lock::Lower;
    }
    Lock::Main
}

pub(super) fn pose(lock: Lock, x: f32, t: f32) -> (f32, f32) {
    let u = 1. - x / ROOT as f32;
    let weight = u * u * (3. - 2. * u);
    // The breeze travels from the shoulder towards the ends. A slower
    // swell and a shorter travelling ripple keep the ends out of phase.
    let a = 1.63 * t - 6.7 * u;
    let b = 1.09 * t - 10.1 * u + 0.65;
    let mut y = weight * (38. * a.sin() + 17. * b.sin() + 6.3 * (2.97 * t - 13.3 * u).sin());
    let mut dx = weight * (10. * (a - 0.74).cos() + 5. * b.cos());
    if lock == Lock::Wisp {
        (dx, y) = pose(Lock::Curl, x, t);
    }
    let (flex, phase) = match lock {
        Lock::Main => (0., 0.),
        Lock::Tip => (32. * ramp(648., 75., x), 1.4),
        Lock::Loop => (22. * ramp(720., 532., x), -0.66),
        Lock::Curl => (49. * ramp(1656., 600., x), 2.9),
        Lock::Wisp => (25. * ramp(1152., 792., x), 1.06),
        Lock::Bridge => (27. * ramp(1656., 2060., x) * ramp(2664., 2080., x), 1.86),
        Lock::Lower => (16. * ramp(1728., 2130., x) * ramp(2664., 2220., x), -1.5),
    };
    y += flex * (0.79 * (1.87 * t - 8. * u + phase).sin() + 0.33 * (2.81 * t - 5.9 * u + phase).sin());
    dx += flex * 0.37 * (1.46 * t - 6.8 * u + phase).cos();
    (dx, y)
}

pub(super) fn displaced(x: f32, y: f32, time: f32) -> (f32, f32) {
    let lock = strand(x as usize, y as usize);
    let w = STEP as f32;
    let left = (x / w).floor() * w;
    let d = (x - left) / w;
    let (ax, ay) = pose(lock, left, time);
    let (bx, by) = pose(lock, left + w, time);
    (x + ax + (bx - ax) * d, y + ay + (by - ay) * d)
}

fn is_hair([r, g, b]: [u8; 3], x: usize, y: usize) -> bool {
    if (TOP..TOP + DEPTH).contains(&y) {
        !super::behind(x, y, [r, g, b]) && g > r && b > g / 4
    } else {
        g > r.saturating_add(1) && b > g / 4
    }
}

impl Wind<glib::Bytes> {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Self {
        let mut sky = vec![0u8; ROOT * (H - TOP_EDGE) * 4];
        // Only paint the region behind the hair. Stars stay on the fixed
        // plane. The central band is already rebuilt by the spectrum.
        for (i, row) in sky.as_chunks_mut::<{ ROOT * 4 }>().0.iter_mut().enumerate() {
            let y = i + TOP_EDGE;
            if (TOP..TOP + DEPTH).contains(&y) {
                continue;
            }
            let mut last = 0;
            let mut left = rgb(0, y);
            for x in 1..=ROOT {
                let c @ [r, g, b] = rgb(x, y);
                let horizon = (TOP - 15..TOP).contains(&y);
                if x != ROOT && (g >= r || (!horizon && (r >= 65 || b > 13))) {
                    continue;
                }
                let right = if x == ROOT { left } else { c };
                if x > last + 1 {
                    for j in last + 1..x {
                        let [r, g, _] = rgb(j, y);
                        if !horizon && r > 48 && r >= g {
                            continue;
                        }
                        let [r, g, b] = std::array::from_fn(|k| {
                            ((left[k] as usize * (x - j) + right[k] as usize * (j - last)) / (x - last)) as u8
                        });
                        row[j * 4..j * 4 + 4].copy_from_slice(&[r, g, b, 255]);
                    }
                }
                left = right;
                last = x;
            }
        }

        let mut strips = Vec::new();
        for joint in 0..BONES {
            let left = joint * STEP;
            let mut bounds = [(H, 0); 7];
            let mut strands = vec![None; WIDTH * (H - TOP_EDGE)];
            for (i, slot) in strands.iter_mut().enumerate() {
                let (x, y) = (left + i % WIDTH, TOP_EDGE + i / WIDTH);
                let c = rgb(x, y);
                if !is_hair(c, x, y) {
                    continue;
                }
                let lock = strand(x.min(left + STEP - 1), y);
                let (a, b) = &mut bounds[lock as usize];
                *a = (*a).min(y);
                *b = (*b).max(y + 1);
                *slot = Some(lock);
            }
            for lock in [Lock::Main, Lock::Tip, Lock::Loop, Lock::Curl, Lock::Wisp, Lock::Bridge, Lock::Lower] {
                let (top, bottom) = bounds[lock as usize];
                if bottom <= top {
                    continue;
                }
                let mut buf = vec![0; WIDTH * (bottom - top) * 4];
                for (i, pixel) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    if strands[(top - TOP_EDGE) * WIDTH + i] == Some(lock) {
                        let [r, g, b] = rgb(left + i % WIDTH, top + i / WIDTH);
                        *pixel = [r, g, b, 255];
                    }
                }
                strips.push(Strip { lock, joint, top, height: bottom - top, image: glib::Bytes::from_owned(buf) });
            }
        }
        Self {
            sky: glib::Bytes::from_owned(sky),
            strips,
            fringe: [Side::Cheek, Side::Loop].map(|side| Fringe::read(side, &rgb)),
        }
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Wind<gdk::Texture> {
        Wind {
            sky: texture(ROOT, H - TOP_EDGE, &self.sky),
            fringe: self.fringe.map(Fringe::upload),
            strips: self
                .strips
                .into_iter()
                .map(|s| Strip {
                    lock: s.lock,
                    joint: s.joint,
                    top: s.top,
                    height: s.height,
                    image: texture(WIDTH, s.height, &s.image),
                })
                .collect(),
        }
    }
}

#[allow(dead_code)]
impl Wind<gdk::Texture> {
    pub(super) fn paint(&self, snap: &gtk::Snapshot, time: f32, pulse: super::motion::Pulse, head: super::head::Pose) {
        snap.append_texture(&self.sky, &Rect::new(0., TOP_EDGE as f32, ROOT as f32, (H - TOP_EDGE) as f32));
        for f in &self.fringe {
            f.paint(snap, time, head);
        }
        if pulse.intensity() > 0.008 {
            let front = gtk::Snapshot::new();
            self.locks(&front, time);
            if let Some(node) = front.to_node() {
                snap.append_node(&node);
                super::wave::draw(snap, &node, time, pulse);
            }
        } else {
            self.locks(snap, time);
        }
    }

    fn locks(&self, snap: &gtk::Snapshot, time: f32) {
        for strip in &self.strips {
            let x = (strip.joint * STEP) as f32;
            let w = STEP as f32;
            let (ax, ay) = pose(strip.lock, x, time);
            let (bx, by) = pose(strip.lock, x + w, time);
            // Keep the transform explicitly 2D so GSK can draw each
            // texture directly instead of flattening a general 4×4 matrix.
            let mat =
                Transform::new().matrix_2d(1. + (bx - ax) / w, (by - ay) / w, 0., 1., x + ax, strip.top as f32 + ay);
            snap.save();
            snap.transform(Some(&mat));
            snap.append_texture(&strip.image, &Rect::new(0., 0., WIDTH as f32, strip.height as f32));
            snap.restore();
        }
    }
}

// A small lock below the cheek hangs freely. The long loop behind the
// head is attached at both ends. Neither reaches the skin of the face.
pub(super) const ROW: usize = 36;
pub(super) const BLEED: usize = 10;

#[derive(Clone, Copy)]
pub(super) enum Side {
    Cheek,
    Loop,
}

impl Side {
    pub(super) fn extent(self) -> (usize, usize, usize, usize) {
        match self {
            Self::Cheek => (2684, 1092, 208, 180),
            Self::Loop => (3680, 840, 380, 684),
        }
    }

    fn left(self, y: usize) -> usize {
        match self {
            Self::Cheek => 2684,
            Self::Loop => line(
                y,
                &[
                    (840, 3686),
                    (886, 3707),
                    (928, 3730),
                    (1000, 3763),
                    (1080, 3793),
                    (1160, 3815),
                    (1240, 3835),
                    (1300, 3848),
                    (1370, 3862),
                    (1430, 3865),
                    (1490, 3861),
                    (1528, 3852),
                ],
            ),
        }
    }

    fn owns(self, x: usize, y: usize, c: [u8; 3]) -> bool {
        let [r, g, b] = c;
        if x < self.left(y) {
            return false;
        }
        if matches!(self, Self::Cheek) {
            if x >= cheek_edge(y.max(1112)) {
                return false;
            }
            // The sky behind the very tip is almost white.
            if (1246..1270).contains(&y) && (2770..2778).contains(&x) && g > r.saturating_sub(6) && r < 169 {
                return true;
            }
            // Warm light hits the inside of the curl under the chin.
            if y < 1134 && (2786..2841).contains(&x) && b > 95 && g > 155 {
                return true;
            }
        }
        if matches!(self, Self::Loop) && y < 1085 {
            // This highlight takes on the colour of the yellow halo.
            return (g > r.saturating_add(1) || (g > 182 && b > 134 && r < 249)) && b > g / 4;
        }
        is_hair(c, x, y)
    }

    pub(super) fn offset(self, y: f32, t: f32) -> f32 {
        match self {
            Self::Cheek => {
                let u = ((y - 1110.) / 156.).clamp(0., 1.);
                u * u * (15. * (t * 1.74 - 2.1 * u).sin() + 5. * (t * 3.2 - 2.75 * u).cos())
            }
            Self::Loop => {
                let u = ((y - 840.) / 684.).clamp(0., 1.);
                (std::f32::consts::PI * u).sin().powi(2)
                    * (25. * (t * 1.48 - 3.7 * u).sin() + 8. * (t * 2.19 - 5.4 * u).sin())
            }
        }
    }
}

pub(super) fn cheek_edge(y: usize) -> usize {
    line(y, &[(1092, 2857), (1111, 2857), (1112, 2886), (1126, 2881), (1180, 2852)])
}

pub(super) fn loop_edge(y: usize) -> usize {
    Side::Loop.left(y)
}

pub(super) fn over_spectrum(x: usize, y: usize) -> bool {
    x < ROOT || (y < 1272 && (2684..2852).contains(&x)) || (y < 1524 && x >= Side::Loop.left(y))
}

pub(super) struct Fringe<T> {
    pub(super) side: Side,
    pub(super) sky: T,
    pub(super) rows: Vec<T>,
}

impl Fringe<glib::Bytes> {
    fn read(side: Side, rgb: &impl Fn(usize, usize) -> [u8; 3]) -> Self {
        let (x, y, w, h) = side.extent();
        let mut sky = vec![0u8; w * (h + BLEED) * 4];
        // A tilt can lift the root a few pixels above its rest position.
        // Fill the extra space behind it to prevent a second, fixed edge.
        for i in 0..BLEED {
            let v = y - BLEED + i;
            let [r, g, b] = rgb(if x < 3000 { x } else { 4072 }, v);
            for j in 0..w {
                if side.owns(x + j, v, rgb(x + j, v)) {
                    let k = (i * w + j) * 4;
                    sky[k..k + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
        }
        let mut rows = Vec::with_capacity(h / ROW);
        for start in (0..h).step_by(ROW) {
            let mut pixels = vec![0; w * (ROW + 6) * 4];
            for i in 0..ROW + 6 {
                let v = y + start + i;
                let l = side.left(v);
                let a = rgb(l, v);
                let b = if matches!(side, Side::Cheek) || a[1] >= a[0] {
                    rgb(if x < 3000 { x } else { 4072 }, v)
                } else {
                    a
                };
                for j in 0..w {
                    let u = x + j;
                    let c = rgb(u, v);
                    if matches!(side, Side::Cheek) && (1246..TOP).contains(&v) && (2769..2780).contains(&u) && i < ROW {
                        let k = ((start + i + BLEED) * w + j) * 4;
                        let [r, g, b] = rgb(2768, v);
                        sky[k..k + 4].copy_from_slice(&[r, g, b, 255]);
                    }
                    if !side.owns(u, v, c) {
                        continue;
                    }
                    let k = (i * w + j) * 4;
                    pixels[k..k + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                    if i < ROW && !(TOP..TOP + DEPTH).contains(&v) {
                        let k = ((start + i + BLEED) * w + j) * 4;
                        sky[k..k + 4].copy_from_slice(&[b[0], b[1], b[2], 255]);
                    }
                }
            }
            rows.push(glib::Bytes::from_owned(pixels));
        }
        Self { side, sky: glib::Bytes::from_owned(sky), rows }
    }

    #[allow(dead_code)]
    fn upload(self) -> Fringe<gdk::Texture> {
        let (_, _, w, h) = self.side.extent();
        Fringe {
            side: self.side,
            sky: texture(w, h + BLEED, &self.sky),
            rows: self.rows.iter().map(|data| texture(w, ROW + 6, data)).collect(),
        }
    }
}

#[allow(dead_code)]
fn texture(w: usize, h: usize, data: &glib::Bytes) -> gdk::Texture {
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, data, w * 4).upcast()
}

#[allow(dead_code)]
impl Fringe<gdk::Texture> {
    fn paint(&self, snap: &gtk::Snapshot, t: f32, head: super::head::Pose) {
        let (x, y, w, h) = self.side.extent();
        snap.append_texture(&self.sky, &Rect::new(x as f32, (y - BLEED) as f32, w as f32, (h + BLEED) as f32));
        let root = match self.side {
            Side::Cheek => 2820.,
            Side::Loop => 3715.,
        };
        let at = |v: f32| {
            let (dx, dy) = head.offset(root, v);
            (dx + self.side.offset(v, t), dy)
        };
        let mut a = at(y as f32);
        for (i, tile) in self.rows.iter().enumerate() {
            let pos = (y + i * ROW) as f32;
            let b = at(pos + ROW as f32);
            let tilt = (head.offset(root + 128., pos).1 - a.1) / 128.;
            let mat = Transform::new().matrix_2d(
                1.,
                tilt,
                (b.0 - a.0) / ROW as f32,
                1. + (b.1 - a.1) / ROW as f32,
                x as f32 + a.0,
                pos + a.1 + (x as f32 - root) * tilt,
            );
            snap.save();
            snap.transform(Some(&mat));
            snap.append_texture(tile, &Rect::new(0., 0., w as f32, (ROW + 6) as f32));
            snap.restore();
            a = b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_roots_stay_pinned_and_the_forks_meet() {
        for step in 0..400 {
            let t = step as f32 * 0.03;
            assert_eq!(pose(Lock::Main, ROOT as f32, t), (0., 0.));
            for (lock, parent, x) in [
                (Lock::Wisp, Lock::Curl, 1152.),
                (Lock::Tip, Lock::Main, 648.),
                (Lock::Loop, Lock::Main, 720.),
                (Lock::Curl, Lock::Main, 1656.),
                (Lock::Bridge, Lock::Main, 1656.),
                (Lock::Lower, Lock::Main, 1728.),
            ] {
                assert_eq!(pose(lock, x, t), pose(parent, x, t));
            }
            for y in [840., 1524.] {
                assert!(Side::Loop.offset(y, t).abs() < 0.001);
            }
            assert_eq!(Side::Cheek.offset(1092., t), 0.);
        }
    }
    #[test]
    fn the_pale_inner_tip_tracks_the_lock_and_not_the_nearby_star() {
        assert!(Side::Cheek.owns(2810, 1105, [251, 243, 205]));
        assert!(Side::Cheek.owns(2775, 1262, [153, 152, 67]));
        assert!(!Side::Cheek.owns(2784, 1076, [255, 255, 255]));
        assert!(!Side::Cheek.owns(2866, 1096, [236, 212, 166]));
    }

    #[test]
    fn joints_do_not_fold_over_in_a_gust() {
        for t in 0..250 {
            for lock in [Lock::Tip, Lock::Main, Lock::Loop, Lock::Curl, Lock::Wisp, Lock::Bridge, Lock::Lower] {
                let mut previous = f32::NEG_INFINITY;
                for k in 0..=BONES {
                    let x = (k * STEP) as f32;
                    let joint = x + pose(lock, x, t as f32 * 0.08).0;
                    assert!(joint - previous > 0.65 * STEP as f32);
                    previous = joint;
                }
            }
        }
    }
}
