//! Two cubic edges describe the aperture
//! left between the eyelids. Bake the small changing silhouette off-thread.

use gtk::{cairo, gdk, glib, graphene::Rect, prelude::*};

pub(super) const X: usize = 2892;
pub(super) const Y: usize = 920;
pub(super) const W: usize = 124;
pub(super) const H: usize = 70;
pub(super) const POSES: usize = 40;

pub(super) struct Blink<T> {
    pub(super) lids: Vec<T>,
    pub(super) eyes: Vec<T>,
}

// Short gaze changes sit between longer fixations. The larger shifts
// happen under the eyelid, not on the beat.
pub(super) const POSITIONS: usize = 24;
pub(super) fn gaze(time: f32) -> f32 {
    let t = time.rem_euclid(34.9);
    let mut from = 0.;
    for (at, to, duration) in [
        (1.78, 0.92, 0.13),
        (3.06, 0.67, 0.11),
        (4.31, 0.14, 0.19),
        (6.04, 0.51, 0.15),
        (8.52, 0.31, 0.16),
        (9.81, 0.96, 0.11),
        (11.92, 0.46, 0.15),
        (14.10, 0.12, 0.14),
        (15.18, 0., 0.16),
        (19.61, 0.27, 0.19),
        (20.75, 0.85, 0.16),
        (23.07, 0.61, 0.16),
        (24.24, 0.17, 0.13),
        (28.37, 0.50, 0.19),
        (30.88, 0., 0.11),
    ] {
        if t < at {
            return from;
        }
        if t < at + duration {
            let p = (t - at) / duration;
            return from + (to - from) * p * p * (3. - 2. * p);
        }
        from = to;
    }
    from
}

fn iris(rgb: &impl Fn(usize, usize) -> [u8; 3], amount: f32) -> glib::Bytes {
    let mut pixels = vec![0; W * H * 4];
    // The left edge is painted against skin. Rebuild the narrow crescent
    // it uncovers from the whites on the other side, under the same lid.
    let rim = |y: usize| {
        let d = (y as f32 - 956.).max(0.);
        2914.86 + d * (0.18 + 0.0048 * d)
    };
    let sample = |x: usize, y: usize| {
        let c = rgb(x, y);
        if (x as f32 + 0.1) < rim(y) || (c[0] > 200 && c[0] > c[1].saturating_add(4)) {
            rgb(2961, (y - 9).min(960))
        } else {
            c
        }
    };
    // Pad the moving area with original pixels. At fractional screen
    // scales the two textures must interpolate the same outer edge.
    for y in 940..984 {
        for x in 2911..2963 {
            let top = 948.7 - (x as f32 - 2916.) * 0.166;
            let c = rgb(x, y);
            let dx = amount * ((y as f32 - top) / 3.8).clamp(0., 1.);
            let offset = ((y - Y) * W + x - X) * 4;
            pixels[offset..offset + 4].copy_from_slice(&[c[2], c[1], c[0], 255]);
            if dx <= 0. || x < 2915 || (x as f32 + 1.) < rim(y) || (c[0] > 238 && c[0] > c[1].saturating_add(3)) {
                continue;
            }
            let u = x as f32 - dx * 4.8;
            let v = y as f32 + dx * 1.25;
            let (a, b) = (u.floor() as usize, v.floor() as usize);
            let mix = |p: [u8; 3], q: [u8; 3], k: f32| {
                std::array::from_fn(|j| (p[j] as f32 + (q[j] as f32 - p[j] as f32) * k).round() as u8)
            };
            let row = |line| mix(sample(a, line), sample(a + 1, line), u.fract());
            let color = mix(row(b), row(b + 1), v.fract());
            let [r, g, b] = mix(c, color, (dx * 4.8).min(1.));
            pixels[offset..offset + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    glib::Bytes::from_owned(pixels)
}

pub(super) fn blink(time: f32) -> f32 {
    // Slow reopening, brief dwell and an occasional softer second blink.
    let t = time.rem_euclid(34.9);
    for (start, pace) in
        [(1.72, 1.), (5.96, 1.12), (9.44, 0.9), (9.79, 0.8), (15.15, 1.13), (20.72, 1.), (24.18, 1.05), (30.84, 0.96)]
    {
        let elapsed = (t - start) / pace;
        if !(0.0..0.288).contains(&elapsed) {
            continue;
        }
        let u = if elapsed < 0.084 { elapsed / 0.084 } else { (0.288 - elapsed) / 0.166 }.min(1.);
        return u * u * (3. - 2. * u);
    }
    0.
}

impl Blink<glib::Bytes> {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Option<Self> {
        let mut skin = vec![0; W * H * 4];
        // Match the cheek and the warm shadow next to the hair on the right.
        for (i, pixel) in skin.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % W, i / W);
            let u = (x as f32 - 69.).max(0.) / 55.;
            let top = rgb(X + 10, Y + 3);
            let bottom = rgb(X + 34, Y + 66);
            let rim = rgb(X + W - 1, Y + y.min(61));
            let c: [u8; 3] = std::array::from_fn(|k| {
                let base = top[k] as f32 + (bottom[k] as f32 - top[k] as f32) * y as f32 / 66.;
                (base + (rim[k] as f32 - base) * u.powf(1.8)).round() as u8
            });
            *pixel = [c[2], c[1], c[0], 255];
        }
        let skin =
            cairo::ImageSurface::create_for_data(skin, cairo::Format::ARgb32, W as i32, H as i32, (W * 4) as i32)
                .ok()?;
        let mut frames = Vec::with_capacity(POSES);
        for i in 1..=POSES {
            let image = cairo::ImageSurface::create(cairo::Format::ARgb32, W as i32, H as i32).ok()?;
            let cr = cairo::Context::new(&image).ok()?;
            draw(&cr, &skin, i as f64 / POSES as f64).ok()?;
            drop(cr);
            frames.push(glib::Bytes::from_owned(image.take_data().ok()?));
        }
        let eyes = (1..=POSITIONS).map(|i| iris(&rgb, i as f32 / POSITIONS as f32)).collect();
        Some(Self { lids: frames, eyes })
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Blink<gdk::Texture> {
        let textures = |v: Vec<glib::Bytes>| {
            v.into_iter()
                .map(|bytes| {
                    gdk::MemoryTexture::new(W as i32, H as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, W * 4)
                        .upcast()
                })
                .collect()
        };
        Blink { lids: textures(self.lids), eyes: textures(self.eyes) }
    }
}

fn draw(cr: &cairo::Context, skin: &cairo::ImageSurface, k: f64) -> Result<(), cairo::Error> {
    let lerp = |a: f64, b: f64| a + (b - a) * k;
    let l = lerp(21., 17.);
    let r = lerp(95., 96.);
    let ly = lerp(29., 42.);
    let ry = lerp(15., 27.);
    let a = lerp(26., 58.);
    let b = lerp(17., 51.);
    let lower_a = lerp(81., 58.);
    let lower_b = lerp(71., 51.);
    let aperture = || {
        cr.move_to(l, ly);
        cr.curve_to(36., a, 77., b, r, ry);
        cr.curve_to(lerp(91., 77.), lower_b, lerp(20., 36.), lower_a, l, ly);
        cr.close_path();
    };
    cr.save()?;
    // Trace around the original lashes below the fine strands of the fringe.
    cr.move_to(0., 46.);
    cr.line_to(0., 39.);
    cr.line_to(11., 23.);
    cr.curve_to(23., 18., 39., 17., 52., 14.);
    cr.line_to(61., 12.);
    cr.curve_to(83., 9., 94., 2., 107., 3.);
    cr.line_to(124., 7.);
    cr.line_to(124., 21.);
    cr.line_to(103., 39.);
    cr.curve_to(69., 66., 27., 81., 0., 46.);
    cr.close_path();
    aperture();
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.clip();
    cr.set_source_surface(skin, 0., 0.)?;
    cr.paint()?;
    for (x, tip) in [(52.5, 67.), (56.5, 72.)] {
        cr.move_to(x, 8.);
        cr.line_to(x + 2.1, 8.);
        cr.line_to(tip, 25.);
        cr.close_path();
        cr.set_source_rgba(0.18, 0.36, 0.27, 0.76);
        cr.fill()?;
    }
    cr.restore()?;

    cr.save()?;
    aperture();
    cr.clip();
    cr.move_to(l, ly);
    cr.curve_to(36., a, 77., b, r, ry);
    cr.set_line_width(11.);
    cr.set_source_rgba(0.17, 0.09, 0.048, 0.19);
    cr.stroke()?;
    cr.restore()?;

    // Very light lid fold above the lash and a tapered outside corner.
    cr.move_to(l + 5., ly - 5.);
    cr.curve_to(44., a - 14., 74., b - 14., r - 4., ry - 6.);
    cr.curve_to(75., b - 12.4, 44., a - 12., l + 5., ly - 5.);
    cr.set_source_rgba(0.52, 0.28, 0.09, 0.31 * k);
    cr.fill()?;
    let thick = lerp(7.2, 3.3);
    cr.move_to(l, ly - 4.);
    cr.curve_to(40., a - thick, 78., b - thick, r, ry - 5.);
    cr.line_to(r + 14., ry - 8. + k * 2.);
    cr.line_to(r + 6., ry - 2.);
    cr.line_to(r + 18., ry + 0.1);
    cr.line_to(r + 5., ry + 1.);
    cr.line_to(r + 12., ry + 5.);
    cr.line_to(r, ry + 1.);
    cr.curve_to(r - 1., ry + 7. - k * 5., r - 5., lerp(36., 35.), r - 10., lerp(47., 38.));
    cr.curve_to(r - 5., lerp(36., 35.), r - 6., ry + 6., r - 5., ry + 2.);
    cr.curve_to(74., b + 1., 37., a + 2., l + 1., ly + 1.);
    cr.line_to(l - 5., ly + 9.);
    cr.line_to(l - 3., ly + 2.);
    cr.line_to(l - 14., ly + lerp(14., 8.));
    cr.line_to(l - 5., ly - 2.);
    cr.line_to(l - 10., ly - 1.);
    cr.close_path();
    let lash = cairo::LinearGradient::new(l, 0., r, 0.);
    for (x, [red, g, blue]) in [
        (0., [37., 30., 12.]),
        (0.21, [14., 45., 30.]),
        (0.39, [5., 96., 66.]),
        (0.72, [20., 28., 13.]),
        (1., [26., 19., 8.]),
    ] {
        lash.add_color_stop_rgb(x, red / 255., g / 255., blue / 255.);
    }
    cr.set_source(&lash)?;
    cr.fill()
}

#[allow(dead_code)]
impl Blink<gdk::Texture> {
    pub(super) fn paint(&self, snap: &gtk::Snapshot, t: f32, voice: f32) {
        let k = blink(t);
        let look = gaze(t);
        let shift = (look * POSITIONS as f32).round() as usize;
        let rect = Rect::new(X as f32, Y as f32, W as f32, H as f32);
        if shift > 0 && k < 1. {
            snap.append_texture(&self.eyes[shift - 1], &rect);
        }
        if k < 0.86 {
            let p = (2932. + look * 4.8, 968. - look * 1.25);
            let shine = (1. - k) * (0.08 + 0.56 * voice);
            super::paint::glow(snap, p, (10., 9.), 0x68ffd9, shine);
            super::paint::glow(snap, (p.0 + 7., p.1 - 5.), (2.6, 2.5), 0xfffbac, shine);
        }
        let pose = (k * POSES as f32).round() as usize;
        if pose == 0 {
            return;
        }
        if k < 0.1 {
            snap.push_opacity((k * 10.) as f64);
        }
        snap.append_texture(&self.lids[pose - 1], &rect);
        if k < 0.1 {
            snap.pop();
        }
    }
}

#[test]
fn fast_close_pause_slower_open() {
    for hz in [60, 144, 200] {
        let frames: Vec<_> = (0..35 * hz).map(|i| blink(i as f32 / hz as f32)).collect();
        assert!(frames.iter().all(|v| (0.0..=1.).contains(v)));
        assert_eq!(frames.windows(2).filter(|k| k[0] == 0. && k[1] > 0.).count(), 8);
        assert!(frames.iter().filter(|&&v| v == 1.).count() >= 8);
        let closing = frames.iter().position(|&v| v > 0.).unwrap();
        let shut = frames.iter().position(|&v| v == 1.).unwrap();
        let open = frames.iter().skip(shut).position(|&v| v == 0.).unwrap();
        assert!(open > shut - closing);
    }
}

#[test]
fn gaze_is_bounded_and_the_longest_saccade_is_hidden() {
    for hz in [60, 144, 200] {
        let mut old = gaze(0.);
        for i in 1..36 * hz {
            let t = i as f32 / hz as f32;
            let p = gaze(t);
            assert!((0.0..=1.).contains(&p));
            assert!((old - p).abs() * (hz as f32) < 11.);
            old = p;
        }
    }
    assert_eq!(gaze(0.), gaze(34.9));
    assert_eq!(blink(1.84), 1.);
    assert!((0.35..0.65).contains(&gaze(1.84)));
}
