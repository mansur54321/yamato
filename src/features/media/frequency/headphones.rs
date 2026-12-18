//! "Частота" — the light follows the illustrator's own lines. The dark
//! background, mint hair and warm skin are not light sources. Build small
//! alpha stencils while the PNG is already open on the spectrum worker.

use std::f32::consts::TAU;

use gtk::{
    gdk, glib,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
};

use super::{
    BANDS, cava,
    motion::Music,
    paint::{glow, rgba},
};

// Local coordinates in the two details, measured in the original 4090 × 2182.
const HEAD: (usize, usize) = (2540, 140);
const ARM: (usize, usize) = (2600, 1352);

#[derive(Clone, Copy)]
enum Sweep {
    Circle,
    Ribbon,
    Fan,
    Trim,
}

pub(super) struct Stencil {
    pub(super) rect: [usize; 4],
    pub(super) bytes: glib::Bytes,
}

#[allow(dead_code)]
struct Layer {
    rect: Rect,
    texture: gdk::MemoryTexture,
}

pub(super) struct Parts<T> {
    pub(super) dial: T,
    pub(super) orbit: T,
    pub(super) crown: T,
    pub(super) band: T,
    pub(super) collar: T,
    pub(super) cuff: T,
    pub(super) side: T,
    pub(super) shoulder: T,
}

pub(super) struct Masks(pub(super) Parts<Stencil>);
#[allow(dead_code)]
pub(super) struct Lights(Parts<Layer>);

fn green([r, g, b]: [u8; 3]) -> bool {
    g > 169 && g > r.saturating_add(2) && g > b.saturating_add(60)
}

impl Masks {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Self {
        let cut =
            |path: Sweep, (ox, oy): (usize, usize), [x, y, w, h]: [usize; 4], keep: fn(i32, i32, [u8; 3]) -> bool| {
                let mut data = vec![0u8; w * h * 4];
                for (i, row) in data.chunks_exact_mut(4 * w).enumerate() {
                    for (j, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let (u, v) = (x + j, y + i);
                        let rgb = rgb(ox + u, oy + v);
                        if keep(u as i32, v as i32, rgb) {
                            let (dx, dy) = (j as f32 + 0.5, i as f32 + 0.5);
                            let (angle, opacity) = match path {
                                Sweep::Circle => (2. * (u as f32 - 716.).atan2(763. - v as f32), 1.),
                                Sweep::Ribbon => (TAU * (dx - 0.22 * dy) / (1.0484 * w as f32), 1.),
                                Sweep::Fan => (4.1 * (dy + dx * 0.07) / h as f32, ((h as f32 - dy) / 165.).min(1.)),
                                Sweep::Trim => (TAU * dx / w as f32, 1.),
                            };
                            let (s, c) = angle.sin_cos();
                            let channel = |k: f32| (127.5 + k * 127.5).round() as u8;
                            // Blue separates the white-hot highlights from the yellow
                            // ink. Let the original show through, even on a loud beat.
                            let white = rgb[2];
                            let coverage = match path {
                                Sweep::Circle => 1. - 0.53 * f32::from(white) / 255.,
                                _ => 1.,
                            };
                            *pixel = [channel(c), channel(s), white, (255. * opacity * coverage).round() as u8];
                        }
                    }
                }
                Stencil { rect: [ox + x, oy + y, w, h], bytes: glib::Bytes::from_owned(data) }
            };
        Self(Parts {
            dial: cut(Sweep::Circle, HEAD, [568, 615, 298, 298], |x, y, [r, g, _]| {
                let d = (x - 716).pow(2) + (y - 763).pow(2);
                (d < 40 * 40 || (128 * 128..142 * 142).contains(&d)) && r > 197 && g > 157
            }),
            // The broad wedges stay attached to the headband. The arcs
            // above them have their own transforms in orbit.rs.
            orbit: cut(Sweep::Circle, HEAD, [422, 387, 672, 724], |x, y, _| {
                let (u, v) = (x as f32 + 0.5, y as f32 + 0.5);
                let angle = (v - 763.).atan2(u - 716.).to_degrees();
                let d = (u - 716.).hypot(v - 763.);
                let cutout = ((109.95..142.45).contains(&angle) && (209.5..365.).contains(&d))
                    || ((142.45..153.4).contains(&angle) && (171.0..298.).contains(&d));
                let vane = ((-82.6..-17.5).contains(&angle) && (260.0..341.).contains(&d))
                    || ((-56.3..-33.6).contains(&angle) && (290.0..443.).contains(&d))
                    || ((-17.5..-3.2).contains(&angle) && (262.0..305.).contains(&d));
                cutout || vane
            }),
            crown: cut(Sweep::Fan, HEAD, [618, 85, 475, 440], |x, y, [r, g, _]| {
                r > 200 && r.saturating_add(3) >= g && (y < 322 || x > 731) && (x < 977 || y > 269)
            }),
            band: cut(Sweep::Circle, HEAD, [560, 320, 196, 310], |x, y, [r, g, b]| {
                let t = y - 324;
                let left = 562 + t * 64 / 100 - t * t / 970;
                r > 220 && g > 204 && b < 235 && x >= left - 5 && x < left + 108 && y < 619
            }),
            collar: cut(Sweep::Ribbon, HEAD, [538, 1031, 244, 116], |x, y, px| {
                // The overlapping band near the jaw is gold. Exclude it even
                // at the lime end of its gradient.
                let dx = x - 595;
                green(px) && y >= 1087 - dx / 9 - dx * dx / 650 && (x >= 595 || y >= 1091)
            }),
            cuff: cut(Sweep::Ribbon, ARM, [256, 406, 131, 145], |x, y, px| {
                green(px)
                    && ((x < 332 && y < 445 && y >= 409 + (x - 258) / 8)
                        || (y >= 471 + (x - 305) / 7 && y <= 491)
                        || (y > 525 && x > 325))
            }),
            side: cut(Sweep::Ribbon, ARM, [487, 351, 328, 201], |x, y, px| {
                green(px) && ((x >= 714 && y < 429 && (y > 397 || x <= 790) && x + y < 1216) || (x < 620 && y >= 535))
            }),
            shoulder: cut(Sweep::Trim, ARM, [292, 39, 315, 300], |x, y, [r, g, b]| {
                r > 201
                    && g > 141
                    && b < 197
                    && g > b.saturating_add(24)
                    && ((x < 331 && y < 92 && 2 * x + y > 687)
                        || ((341..407).contains(&x) && y < 164)
                        || ((472..533).contains(&x) && (47..102).contains(&y))
                        || ((490..545).contains(&x) && y > 230))
            }),
        })
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Lights {
        let upload = |stencil: Stencil| {
            let [x, y, w, h] = stencil.rect;
            Layer {
                rect: Rect::new(x as f32, y as f32, w as f32, h as f32),
                texture: gdk::MemoryTexture::new(
                    w as i32,
                    h as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &stencil.bytes,
                    w * 4,
                ),
            }
        };
        let p = self.0;
        Lights(Parts {
            dial: upload(p.dial),
            orbit: upload(p.orbit),
            crown: upload(p.crown),
            band: upload(p.band),
            collar: upload(p.collar),
            cuff: upload(p.cuff),
            side: upload(p.side),
            shoulder: upload(p.shoulder),
        })
    }
}

#[allow(dead_code)]
impl Layer {
    /// Texture R and G hold a unit vector around the light path. Rotate the
    /// colour coefficients, leaving the artwork, alpha and geometry untouched.
    /// The renderer can sample the texture directly without a mask pass.
    fn sweep(&self, snap: &gtk::Snapshot, phase: f32, amplitude: f32, base: [f32; 3], tint: [f32; 3]) {
        if amplitude < 0.004 {
            return;
        }
        let (s, c) = phase.sin_cos();
        let [r, g, b] = tint;
        let offset = |i: usize| base[i] - (c + s) * tint[i];
        let matrix = gtk::graphene::Matrix::from_float([
            2. * c * r,
            2. * c * g,
            2. * c * b,
            0.,
            2. * s * r,
            2. * s * g,
            2. * s * b,
            0.,
            0.,
            0.14,
            0.51,
            0.,
            0.,
            0.,
            0.,
            amplitude.min(0.79),
        ]);
        snap.push_color_matrix(&matrix, &gtk::graphene::Vec4::new(offset(0), offset(1), offset(2), 0.));
        snap.append_texture(&self.texture, &self.rect);
        snap.pop();
    }

    fn gold(&self, snap: &gtk::Snapshot, angle: f32, strength: f32) {
        self.sweep(snap, 2. * (angle + 128.).to_radians(), 0.75 * strength, [1., 0.90, -0.59], [0., 0.13, 1.54]);
    }

    fn pulse(&self, snap: &gtk::Snapshot, phase: f32, strength: f32) {
        self.sweep(snap, (phase + 0.72) * TAU, 0.89 * strength, [0.69, 1., -1.20], [0.51, 0., 2.02]);
    }
}

// The printed label occupies the upper-left of the dial and there are
// three physical indicators at the bottom. Leave both clear.
pub(super) fn radial_spectrum(snap: &gtk::Snapshot, levels: &[f32; BANDS], energy: f32) {
    const N: usize = 42;
    snap.save();
    snap.translate(&Point::new(3256., 903.));
    for i in 0..N {
        let amplitude = levels[cava::bins(i, N)].iter().copied().fold(0., f32::max);
        let k = (amplitude / 192.).min(1.).sqrt();
        let angle = if i < 7 { 127. + 4.7 * i as f32 } else { -88. + (i - 7) as f32 * 4.34 };
        let h = 3. + 26. * k;
        let color = if i < 14 {
            0xffac18
        } else if i < 29 {
            0xffdd3a
        } else {
            0x40ffd4
        };
        let alpha = (0.27 * energy + 0.87 * k).min(0.97);
        snap.save();
        snap.rotate(angle);
        snap.append_linear_gradient(
            &Rect::new(126. - h, -2.28, h, 4.56),
            &Point::new(126., 0.),
            &Point::new(126. - h, 0.),
            &[
                gsk::ColorStop::new(0., rgba(color, 0.31 * alpha)),
                gsk::ColorStop::new(0.72, rgba(color, alpha)),
                gsk::ColorStop::new(1., rgba(0xffffdc, alpha)),
            ],
        );
        snap.restore();
    }
    snap.restore();
}

#[allow(dead_code)]
impl Lights {
    pub(super) fn paint(&self, snap: &gtk::Snapshot, m: Music, levels: &[f32; BANDS]) {
        let p = &self.0;
        let power = m.energy();
        let turn = m.turns * 360.;
        let low = 0.28 * power + 0.39 * m.bass + 0.44 * m.beat;
        let lead = 0.30 * power + 0.75 * m.mid;
        let top = 0.28 * power + 0.82 * m.high;
        // Two sweeps running in opposite directions. The cone itself
        // responds to pressure, even under a sustained low note.
        p.dial.gold(snap, turn * 1.5, 0.44 * power + low);
        p.orbit.gold(snap, 70. - turn, 0.4 * power + lead);
        radial_spectrum(snap, levels, power);
        let r = 52. + 76. * low;
        glow(snap, (3262., 909.), (r, r), 0xffc126, 0.77 * low);
        glow(snap, (3262., 909.), (19. + 29. * low, 19. + 29. * low), 0xfffee4, low);
        let a = (turn * 1.5 + 128.).to_radians();
        let edge = (3256. + 135. * a.sin(), 903. - 135. * a.cos());
        glow(snap, edge, (39., 39.), 0xffc223, 0.7 * power);
        glow(snap, edge, (12., 12.), 0xffffdb, power);
        for (x, y, color, level) in
            [(3201., 1003., 0xff4d0b, low), (3238., 1011., 0x9aff09, lead), (3276., 1013., 0xff3a19, top)]
        {
            glow(snap, (x, y), (11., 25.), color, level);
        }
        p.crown.sweep(snap, 4.1 * (0.72 - 0.54 * top - 0.1 * m.beat), 0.87 * top, [1., 0.65, -1.36], [0., 0.38, 2.32]);
        p.band.gold(snap, 260. + turn * 0.5, lead);
    }

    pub(super) fn body(&self, snap: &gtk::Snapshot, m: Music, lift: f32) {
        let p = &self.0;
        let power = m.energy();
        let lead = 0.30 * power + 0.75 * m.mid;
        let top = 0.28 * power + 0.82 * m.high;
        let relay = m.turns * 1.5;
        p.collar.pulse(snap, relay, 0.42 * power + 0.64 * m.bass + 0.25 * m.beat);
        p.side.pulse(snap, relay - 0.14, 0.43 * power + 0.42 * m.tail + 0.24 * m.mid);
        p.cuff.pulse(snap, relay - 0.26, 0.36 * power + 0.48 * m.tail + 0.3 * m.high);
        snap.save();
        snap.translate(&Point::new(0., -lift));
        p.shoulder.sweep(snap, -TAU * m.turns, 0.63 * lead + 0.39 * power, [1., 0.83, -0.5], [0., 0.18, 1.48]);
        glow(snap, (2980., 1471.), (48., 53.), 0xffe456, 0.64 * top);
        glow(snap, (2980., 1471.), (22. + 26. * top, 3.), 0xffffff, top);
        glow(snap, (2980., 1471.), (3., 19. + 18. * top), 0xffffff, top);
        snap.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_artwork_lights_the_bands_but_leaves_hair_and_skin_alone() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("styles").join(super::super::FILE);
        let img = gtk::gdk_pixbuf::Pixbuf::from_file(path).unwrap();
        let data = img.read_pixel_bytes();
        for &(u, v) in super::super::album::SKY {
            // The widest sparkle spans 12.4 units to either side. A real
            // star is a bright centre with only dark sky around it.
            let x = (u * 4.09).round() as usize;
            let y = (v * 4.09).round() as usize;
            let mut peak = 0;
            for j in y - 51..=y + 51 {
                for i in x - 51..=x + 51 {
                    let k = j * img.rowstride() as usize + i * img.n_channels() as usize;
                    if i.abs_diff(x) <= 8 && j.abs_diff(y) <= 8 {
                        peak = peak.max(data[k]);
                    } else {
                        assert!(
                            data[k] < 64 && data[k + 1] <= data[k].saturating_add(5),
                            "sparkle at ({u}, {v}) hits the foreground"
                        );
                    }
                }
            }
            assert!(peak > 187, "missing star at ({u}, {v})");
        }
        let p = Masks::read(|x, y| {
            let offset = y * img.rowstride() as usize + x * img.n_channels() as usize;
            [data[offset], data[offset + 1], data[offset + 2]]
        })
        .0;
        let lit = |layer: &Stencil, x: usize, y: usize| {
            let [l, t, width, height] = layer.rect;
            (l..l + width).contains(&x)
                && (t..t + height).contains(&y)
                && layer.bytes[4 * ((y - t) * width + x - l) + 3] > 0
        };
        for (layer, x, y) in [
            (&p.dial, 3260, 881),
            (&p.band, 3210, 555),
            (&p.orbit, 3510, 619),
            (&p.crown, 3347, 412),
            (&p.collar, 3192, 1235),
            (&p.collar, 3275, 1255),
            (&p.cuff, 2891, 1781),
            (&p.side, 3360, 1734),
            (&p.side, 3336, 1764),
            (&p.shoulder, 3131, 1603),
        ] {
            assert!(lit(layer, x, y), "unlit emitter at ({x}, {y})");
        }
        let layers = [p.dial, p.band, p.orbit, p.crown, p.collar, p.cuff, p.side, p.shoulder];
        for (x, y) in [
            (2945, 993),
            (3009, 1024),
            (3190, 1213),
            (3252, 1242),
            (3171, 1315),
            (3130, 1392),
            (3537, 390),
            (2890, 1758),
            (2907, 1811),
            (2954, 1857),
            (3353, 1750),
            (3339, 1813),
            (3417, 1484),
        ] {
            assert!(layers.iter().all(|l| !lit(l, x, y)), "painted outside the light at ({x}, {y})");
        }
    }
}
