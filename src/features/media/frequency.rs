//! Input-transparent motion over the original wallpaper. The Frequency
//! print uses one set of source-space layers for all displays and previews.

mod album;
mod atlas;
mod blink;
mod breath;
mod head;
mod headphones;
mod motion;
mod orbit;
mod paint;
mod wave;
mod wind;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, gdk_pixbuf::Pixbuf, gio, glib, graphene, gsk, prelude::*};
use gtk4_layer_shell::{Edge, Layer, LayerShell};

use super::cava::{self, BANDS, Cava};
use crate::app::Shell;
use crate::features::audio::pulse::{Audio, AudioState};
use crate::features::winter;
use crate::style;

const FILE: &str = "miku/walls/Frequency - 204407.png";
const W: usize = 4090;
const H: usize = 2182;
const TOP: usize = 1261;
const DEPTH: usize = 496;
const PITCH: f32 = 16.08;
const COLUMNS: usize = 255;

fn design(path: &Path) -> Option<&'static album::Design> {
    let item = album::PRINTS.iter().find(|item| path.ends_with(item.file))?;
    // An identically named download is not the same drawing.
    (path.canonicalize().ok()? == style::styles_dir().join(item.file).canonicalize().ok()?).then_some(item)
}

pub(in crate::features) fn motif(path: &Path) -> Option<&'static str> {
    design(path).map(|d| crate::i18n::tr(d.motif))
}

pub(in crate::features) fn matches(path: &Path) -> bool {
    design(path).is_some()
}

// The skin and the gold line share a hue. Trace the neck and shoulder in
// source coordinates, including the little triangle to the right of the neck.
// Every other strand, down to the flyaways, is read from the artwork itself.
fn behind(x: usize, y: usize, [r, g, b]: [u8; 3]) -> bool {
    // A few pixels of green light spill over the painted bars underneath
    // the left curl. Keep these in the sky, but not the pale mint highlights.
    let spill = if x < 530 && r > 75 && g > b.saturating_add(20) {
        17
    } else if r > 115 {
        4
    } else {
        1
    };
    if g > r.saturating_add(spill) || b > g.saturating_add(1) {
        return false;
    }
    if !(2816..3800).contains(&x) {
        return true;
    }
    if y < 1305 && x >= 3325 + (y - TOP) / 3 && x < 3366 - (y - TOP) * 2 / 5 {
        return true;
    }
    let edge = match y {
        1261..1290 => 3083 + (y - TOP) / 7,
        1290..1330 => 3082 - (y - 1290) * 5 / 2,
        1330..1385 => 2982 - (y - 1330) / 2,
        1385..1396 => 2934 - (y - 1385) * 2,
        1396..1420 => 2912 - (y - 1396) / 2,
        1420..1436 => 2890,
        1436..1496 => 2890 - (y - 1436),
        _ => 2816,
    };
    x < edge
}

struct Sky {
    wind: wind::Wind<glib::Bytes>,
    head: head::Head<glib::Bytes>,
    blink: blink::Blink<glib::Bytes>,
    breath: breath::Breath<glib::Bytes>,
    orbits: orbit::Orbits<glib::Bytes>,
    lights: headphones::Masks,
    pixels: glib::Bytes,
    starts: [usize; COLUMNS],
}

fn read_sky(file: &Path) -> Option<Sky> {
    let (_, file_width, file_height) = Pixbuf::file_info(file)?;
    if (file_width, file_height) != (W as i32, H as i32) {
        return None;
    }
    let img = Pixbuf::from_file(file).ok()?;
    if img.width() != W as i32 || img.height() != H as i32 {
        return None;
    }
    let data = img.read_pixel_bytes();
    let stride = img.rowstride() as usize;
    let channels = img.n_channels() as usize;
    let rgb = |x, y| {
        let p: usize = y * stride + x * channels;
        [data[p], data[p + 1], data[p + 2]]
    };
    let mut bgra = vec![0; W * DEPTH * 4];
    let mut row = [[0u8; 3]; W];
    for (dy, pixels) in bgra.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
        let y = TOP + dy;
        // Recover the quiet sky from either side of each painted bar. The
        // first few rows are all glow, so use the sky just beneath them.
        let mut prev = None;
        for x in 0..W {
            let line = y.max(1305);
            let c @ [r, g, b] = rgb(x, line);
            if !(r > g && r - g < 10 && r < 59 && b <= 11 && behind(x, line, c)) {
                continue;
            }
            if let Some(at) = prev {
                let start: [u8; 3] = row[at];
                let n = x - at;
                for (i, slot) in row[at..x].iter_mut().enumerate().skip(1) {
                    *slot =
                        std::array::from_fn(|k| ((start[k] as usize * (n - i) + c[k] as usize * i + n / 2) / n) as u8);
                }
            } else {
                row[..x].fill(c);
            }
            row[x] = c;
            prev = Some(x);
        }
        if let Some(at) = prev {
            let end = row[at];
            row[at + 1..].fill(end);
        }
        for (x, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let gap = behind(x, y, rgb(x, y));
            if !gap && !wind::over_spectrum(x, y) {
                continue;
            }
            let mut c = row[x];
            if dy < 11 {
                let glow = rgb(2, y);
                for (k, v) in c.iter_mut().enumerate() {
                    *v = glow[k].saturating_add((v.saturating_sub([34, 30, 0][k]) as usize * dy / 11) as u8);
                }
            }
            *px = [c[2], c[1], c[0], if gap { 255 } else { 0 }];
        }
    }
    let starts = std::array::from_fn(|i| {
        let left = (i as f32 * PITCH) as usize;
        (0..DEPTH).find(|&dy| (left..(left + 16).min(W)).any(|x| bgra[(dy * W + x) * 4 + 3] > 0)).unwrap_or(DEPTH)
    });
    // The visible gaps still choose the bands. The rebuilt sky and bars
    // must also fill the space exposed when a strand lifts.
    for (i, row) in bgra.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if wind::over_spectrum(x, TOP + i) {
                px[3] = 255;
            }
        }
    }
    // Keep the sky in the same coordinates as the hair, even for a
    // thumbnail whose aspect ratio differs from that of the monitor.
    let pixels = glib::Bytes::from_owned(bgra);
    Some(Sky {
        wind: wind::Wind::read(rgb),
        head: head::Head::read(rgb),
        blink: blink::Blink::read(rgb)?,
        breath: breath::Breath::read(rgb),
        pixels,
        starts,
        lights: headphones::Masks::read(rgb),
        orbits: orbit::Orbits::read(rgb),
    })
}

thread_local! {
    static GPU_SCALE: Cell<f32> = const { Cell::new(0.) };
}

fn sweep_light(snap: &gtk::Snapshot, light: &Option<atlas::LightGpu>, phase: f32, amplitude: f32, base: [f32; 3], tint: [f32; 3]) {
    if amplitude < 0.004 { return; }
    let Some(light) = light else { return };
    let (s, c) = phase.sin_cos();
    let [r, g, b] = tint;
    let offset = |i: usize| base[i] - (c + s) * tint[i];
    let matrix = gtk::graphene::Matrix::from_float([
        2. * c * r, 2. * c * g, 2. * c * b, 0.,
        2. * s * r, 2. * s * g, 2. * s * b, 0.,
        0., 0.14, 0.51, 0.,
        0., 0., 0., amplitude.min(0.79),
    ]);
    snap.push_color_matrix(&matrix, &gtk::graphene::Vec4::new(offset(0), offset(1), offset(2), 0.));
    snap.append_texture(&light.texture, &light.rect);
    snap.pop();
}

fn gold_light(snap: &gtk::Snapshot, light: &Option<atlas::LightGpu>, angle: f32, strength: f32) {
    sweep_light(snap, light, 2. * (angle + 128.).to_radians(), 0.75 * strength, [1., 0.90, -0.59], [0., 0.13, 1.54]);
}

fn pulse_light(snap: &gtk::Snapshot, light: &Option<atlas::LightGpu>, phase: f32, strength: f32) {
    sweep_light(snap, light, (phase + 0.72) * std::f32::consts::TAU, 0.89 * strength, [0.69, 1., -1.20], [0.51, 0., 2.02]);
}

fn sprite_at(snap: &gtk::Snapshot, sp: &Option<atlas::GpuSprite>, ox: f32, oy: f32) {
    if let Some(sp) = sp {
        snap.append_texture(&sp.texture, &graphene::Rect::new(ox + sp.rect.x(), oy + sp.rect.y(), sp.rect.width(), sp.rect.height()));
    }
}

fn output_size(screen: &gdk::Monitor) -> (i32, i32, i32) {
    let geo = screen.geometry();
    (geo.width(), geo.height(), screen.scale_factor())
}

struct Strip {
    pending: RefCell<Option<atlas::RawPack>>,
    gpu: RefCell<Option<Rc<atlas::GpuPack>>>,
    columns: Vec<(f32, f32, std::ops::Range<usize>)>,
}

impl Strip {
    fn new(raw: atlas::RawPack, width: i32, place: Fit) -> Self {
        let starts = raw.starts;
        let source = |i: usize| i as f32 * PITCH + 1.;
        let position = |i: usize| place.x + source(i) * place.scale;
        let indices = (0..COLUMNS)
            .filter(|&i| {
                (starts[i] < DEPTH || wind::over_spectrum((i as f32 * PITCH) as usize, TOP))
                    && position(i + 1) > 0.
                    && position(i) < width as f32
            })
            .collect::<Vec<_>>();
        let count = indices.iter().filter(|&&i| starts[i] < 36).count().max(1);
        let mut band = 0;
        let mut columns = Vec::new();
        for &i in &indices {
            let index = if starts[i] < 36 {
                band += 1;
                band - 1
            } else {
                i * count / COLUMNS
            };
            let floor = if wind::over_spectrum((i as f32 * PITCH) as usize, TOP) { 0 } else { starts[i] };
            columns.push((source(i), floor as f32, cava::bins(index, count)));
        }
        Self { pending: RefCell::new(Some(raw)), gpu: RefCell::new(None), columns }
    }

    fn upload(&self, renderer: Option<&gsk::Renderer>) {
        if self.gpu.borrow().is_some() { return; }
        if let Some(raw) = self.pending.borrow_mut().take()
            && let Some(pack) = raw.upload(renderer)
        {
            *self.gpu.borrow_mut() = Some(Rc::new(pack));
        }
    }

    fn snapshot_pack(
        &self,
        snap: &gtk::Snapshot,
        gpu: &atlas::GpuPack,
        t: f32,
        m: motion::Music,
        levels: &[f32; BANDS],
        vis_y: (f32, f32),
    ) {
        // 1. Spectrum sky mask & bars + wind sky.
        let active_spectrum = levels.iter().any(|&v| v != 0.);
        if !active_spectrum
            && let Some(sky) = &gpu.static_sky
        {
            snap.append_node(sky);
        } else {
            let bounds = graphene::Rect::new(0., TOP as f32, W as f32, DEPTH as f32);
            snap.append_texture(&gpu.mask.texture, &bounds);
            if active_spectrum {
                let width = 13.25;
                let stops = [
                    gsk::ColorStop::new(0., gdk::RGBA::new(1., 0.98, 0.79, 1.)),
                    gsk::ColorStop::new(0.10, gdk::RGBA::new(1., 1., 0.98, 1.)),
                    gsk::ColorStop::new(0.40, gdk::RGBA::new(0.99, 0.97, 0.14, 1.)),
                    gsk::ColorStop::new(0.71, gdk::RGBA::new(0.95, 0.68, 0.10, 0.99)),
                    gsk::ColorStop::new(0.86, gdk::RGBA::new(1., 0.85, 0.40, 0.44)),
                    gsk::ColorStop::new(1., gdk::RGBA::new(1., 0.89, 0.63, 0.)),
                ];
                let mut masked = false;
                for (x, start, range) in &self.columns {
                    let level = levels[range.clone()].iter().copied().fold(0., f32::max);
                    if level <= 0. { continue; }
                    let h = (level * (0.94 / 255.) * bounds.height() + 8.).min(bounds.height());
                    if h <= *start { continue; }
                    if !masked && x + width > wind::ROOT as f32 {
                        masked = true;
                        snap.push_clip(&graphene::Rect::new(*x, bounds.y(), W as f32 - x, bounds.height()));
                        snap.push_mask(gsk::MaskMode::Alpha);
                        snap.append_texture(&gpu.mask.texture, &bounds);
                        snap.pop();
                    }
                    snap.append_linear_gradient(
                        &graphene::Rect::new(*x, bounds.y(), width, h),
                        &graphene::Point::new(*x, bounds.y()),
                        &graphene::Point::new(*x, bounds.y() + h),
                        &stops,
                    );
                }
                if masked {
                    snap.pop();
                    snap.pop();
                }
            }
            sprite_at(snap, &gpu.wind_sky_top, 0., wind::TOP_EDGE as f32);
            sprite_at(snap, &gpu.wind_sky_bot, 0., (TOP + DEPTH) as f32);
        }

        // 2. Fringes + wind hair strips (culling layers wholly outside the Cover viewport).
        let pose = head::Pose::new(t);
        let wind_t = t + 0.11 * m.drift;
        for (idx, side) in [wind::Side::Cheek, wind::Side::Loop].into_iter().enumerate() {
            let (fx, fy, _, _) = side.extent();
            sprite_at(snap, &gpu.fringe_sky[idx], fx as f32, (fy - wind::BLEED) as f32);
            let root = match side {
                wind::Side::Cheek => 2820.,
                wind::Side::Loop => 3715.,
            };
            let at = |v: f32| {
                let (dx, dy) = pose.offset(root, v);
                (dx + side.offset(v, wind_t), dy)
            };
            for (ri, tile) in &gpu.fringe_rows[idx] {
                let pos = (fy + ri * wind::ROW) as f32;
                let y_lo = pos + tile.rect.y();
                if y_lo + tile.rect.height() < vis_y.0 || y_lo > vis_y.1 {
                    continue;
                }
                let a = at(pos);
                let b = at(pos + wind::ROW as f32);
                let tilt = (pose.offset(root + 128., pos).1 - a.1) / 128.;
                let mat = gsk::Transform::new().matrix_2d(
                    1.,
                    tilt,
                    (b.0 - a.0) / wind::ROW as f32,
                    1. + (b.1 - a.1) / wind::ROW as f32,
                    fx as f32 + a.0,
                    pos + a.1 + (fx as f32 - root) * tilt,
                );
                snap.save();
                snap.transform(Some(&mat));
                snap.append_texture(&tile.texture, &tile.rect);
                snap.restore();
            }
        }
        let draw_locks = |s: &gtk::Snapshot| {
            let w = wind::STEP as f32;
            for st in &gpu.wind_strips {
                let y_lo = st.top as f32 + st.sprite.rect.y();
                if y_lo + st.sprite.rect.height() < vis_y.0 || y_lo > vis_y.1 {
                    continue;
                }
                let x = (st.joint * wind::STEP) as f32;
                let (ax, ay) = wind::pose(st.lock, x, wind_t);
                let (bx, by) = wind::pose(st.lock, x + w, wind_t);
                let mat = gsk::Transform::new().matrix_2d(
                    1. + (bx - ax) / w,
                    (by - ay) / w,
                    0.,
                    1.,
                    x + ax,
                    st.top as f32 + ay,
                );
                s.save();
                s.transform(Some(&mat));
                s.append_texture(&st.sprite.texture, &st.sprite.rect);
                s.restore();
            }
        };
        if m.pulse.intensity() > 0.008 {
            let front = gtk::Snapshot::new();
            draw_locks(&front);
            if let Some(node) = front.to_node() {
                snap.append_node(&node);
                wave::draw(snap, &node, wind_t, m.pulse);
            }
        } else {
            draw_locks(snap);
        }

        // 3. Head plate, smile mouth, non-empty patches, fixed stars.
        snap.save();
        pose.apply(snap);
        sprite_at(snap, &gpu.head_plate, head::LEFT as f32, head::TOP as f32);
        let sk = head::smile(pose.time);
        if sk > 0.001
            && let Some(mouth) = &gpu.head_mouth
        {
            snap.transform(Some(&gsk::Transform::new().matrix_2d(1. + 0.012 * sk, -0.055 * sk, 0., 1., 2900., 1088.)));
            snap.append_texture(&mouth.texture, &mouth.rect);
        }
        snap.restore();
        for p in &gpu.head_patches {
            let [x, y, pw, ph] = p.rect.map(|v| v as f32);
            let y_lo = y + p.sprite.rect.y();
            if y_lo + p.sprite.rect.height() < vis_y.0 || y_lo > vis_y.1 {
                continue;
            }
            let b = pose.offset(x + pw, y);
            let c = pose.offset(x, y + ph);
            let a = if p.lower {
                let d = pose.offset(x + pw, y + ph);
                (b.0 + c.0 - d.0, b.1 + c.1 - d.1)
            } else {
                pose.offset(x, y)
            };
            let mat = gsk::Transform::new().matrix_2d(
                1. + (b.0 - a.0) / pw,
                (b.1 - a.1) / pw,
                (c.0 - a.0) / ph,
                1. + (c.1 - a.1) / ph,
                x + a.0,
                y + a.1,
            );
            snap.save();
            snap.transform(Some(&mat));
            snap.append_texture(&p.sprite.texture, &p.sprite.rect);
            snap.restore();
        }
        if let Some(stars) = &gpu.head_stars_node {
            snap.append_node(stars);
        }

        // 4. Breathing shoulder.
        let lift = breath::lift(t);
        let [neck, top, bottom, arm] = breath::JOINTS.map(|j| j as f32);
        let bpose = [neck, top - lift, bottom - lift, arm];
        for (i, bsp) in gpu.breath.iter().enumerate() {
            if let Some(bsp) = bsp {
                let bh = bpose[i + 1] - bpose[i];
                let sy = bh / (breath::JOINTS[i + 1] - breath::JOINTS[i]) as f32;
                snap.append_texture(
                    &bsp.texture,
                    &graphene::Rect::new(
                        breath::X as f32 + bsp.rect.x(),
                        bpose[i] + bsp.rect.y() * sy,
                        bsp.rect.width(),
                        bsp.rect.height() * sy,
                    ),
                );
            }
        }

        // 5. Body lights (only when music is playing).
        let energy = m.energy();
        if energy > 0. {
            gpu.with_lights(|lights| {
                let lead = 0.30 * energy + 0.75 * m.mid;
                let top_e = 0.28 * energy + 0.82 * m.high;
                let relay = m.turns * 1.5;
                pulse_light(snap, &lights[4], relay, 0.42 * energy + 0.64 * m.bass + 0.25 * m.beat);
                pulse_light(snap, &lights[6], relay - 0.14, 0.43 * energy + 0.42 * m.tail + 0.24 * m.mid);
                pulse_light(snap, &lights[5], relay - 0.26, 0.36 * energy + 0.48 * m.tail + 0.3 * m.high);
                snap.save();
                snap.translate(&graphene::Point::new(0., -lift));
                sweep_light(snap, &lights[7], -std::f32::consts::TAU * m.turns, 0.63 * lead + 0.39 * energy, [1., 0.83, -0.5], [0., 0.18, 1.48]);
                paint::glow(snap, (2980., 1471.), (48., 53.), 0xffe456, 0.64 * top_e);
                paint::glow(snap, (2980., 1471.), (22. + 26. * top_e, 3.), 0xffffff, top_e);
                paint::glow(snap, (2980., 1471.), (3., 19. + 18. * top_e), 0xffffff, top_e);
                snap.restore();
            });
        }

        // 6. Under head pose: orbits base, headphone lights, orbits rings, blink.
        snap.save();
        pose.apply(snap);
        sprite_at(snap, &gpu.orbits_plate, orbit::PLATE.0 as f32, orbit::PLATE.1 as f32);
        if energy > 0. {
            gpu.with_lights(|lights| {
                let turn = m.turns * 360.;
                let low = 0.28 * energy + 0.39 * m.bass + 0.44 * m.beat;
                let lead = 0.30 * energy + 0.75 * m.mid;
                let top_e = 0.28 * energy + 0.82 * m.high;
                gold_light(snap, &lights[0], turn * 1.5, 0.44 * energy + low);
                gold_light(snap, &lights[1], 70. - turn, 0.4 * energy + lead);
                headphones::radial_spectrum(snap, levels, energy);
                let r = 52. + 76. * low;
                paint::glow(snap, (3262., 909.), (r, r), 0xffc126, 0.77 * low);
                paint::glow(snap, (3262., 909.), (19. + 29. * low, 19. + 29. * low), 0xfffee4, low);
                let a = (turn * 1.5 + 128.).to_radians();
                let edge = (3256. + 135. * a.sin(), 903. - 135. * a.cos());
                paint::glow(snap, edge, (39., 39.), 0xffc223, 0.7 * energy);
                paint::glow(snap, edge, (12., 12.), 0xffffdb, energy);
                for (gx, gy, col, lvl) in [
                    (3201., 1003., 0xff4d0b, low),
                    (3238., 1011., 0x9aff09, lead),
                    (3276., 1013., 0xff3a19, top_e),
                ] {
                    paint::glow(snap, (gx, gy), (11., 25.), col, lvl);
                }
                sweep_light(snap, &lights[2], 4.1 * (0.72 - 0.54 * top_e - 0.1 * m.beat), 0.87 * top_e, [1., 0.65, -1.36], [0., 0.38, 2.32]);
                gold_light(snap, &lights[3], 260. + turn * 0.5, lead);
            });
        }
        for (arc, ring) in orbit::ARCS.iter().zip(&gpu.orbits_rings) {
            let angle = arc.angle(t, m);
            let (sx, sy) = arc.scale(t, m.tail);
            let d = arc.span() as f32;
            snap.save();
            snap.translate(&graphene::Point::new(arc.x, arc.y));
            snap.scale(sx, sy);
            snap.rotate(angle);
            sprite_at(snap, ring, -d, -d);
            let a = arc.sweep.to_radians();
            let tip = (arc.radius * a.cos(), arc.radius * a.sin());
            let x = arc.x + sx * arc.radius * (angle.to_radians() + a).cos();
            let r = (arc.width * (0.89 + 0.84 * energy)).min((x - 3014.) / sx);
            paint::glow(snap, tip, (r, r), 0xffd33d, 0.36 + 0.34 * m.mid);
            paint::glow(snap, tip, (r * 0.38, r * 0.38), 0xffffd4, 0.49 + 0.45 * m.beat);
            snap.restore();
        }
        let bk = blink::blink(t);
        let look = blink::gaze(t);
        let shift = (look * blink::POSITIONS as f32).round() as usize;
        if shift > 0 && bk < 1. {
            sprite_at(snap, &gpu.blink_eyes[shift - 1], blink::X as f32, blink::Y as f32);
        }
        if bk < 0.86 {
            let p = (2932. + look * 4.8, 968. - look * 1.25);
            let shine = (1. - bk) * (0.08 + 0.56 * m.mid);
            paint::glow(snap, p, (10., 9.), 0x68ffd9, shine);
            paint::glow(snap, (p.0 + 7., p.1 - 5.), (2.6, 2.5), 0xfffbac, shine);
        }
        let lid = (bk * blink::POSES as f32).round() as usize;
        if lid > 0 {
            if bk < 0.1 { snap.push_opacity((bk * 10.) as f64); }
            sprite_at(snap, &gpu.blink_lids[lid - 1], blink::X as f32, blink::Y as f32);
            if bk < 0.1 { snap.pop(); }
        }
        snap.restore();
    }
}

// The wall follows the output, even for a browser tab without MPRIS. Let
// tails settle before releasing the shared analyser when the sink idles.
pub(super) fn listen(shell: &Shell, view: &Rc<Cava>) {
    let Some(audio) = shell.get::<Audio>() else {
        view.set_running(true);
        return;
    };
    let weak = Rc::downgrade(view);
    let playing = Cell::new(false);
    let stop = Rc::new(RefCell::new(None::<glib::SourceId>));
    let changed = move |state: &AudioState| {
        let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
        let sink = state.sink();
        let on = state
            .streams
            .iter()
            .any(|s| !s.corked && !s.mute && s.volume > 0. && sink.is_none_or(|d| d.index == s.device_index));
        if playing.replace(on) != on {
            if let Some(id) = stop.take() {
                id.remove();
            }
            if on {
                view.set_running(true);
            } else {
                let (weak, slot) = (weak.clone(), stop.clone());
                // A short pause, scrub or track change should not rebuild
                // CAVA's FFT plans on the first beat of the next track.
                stop.replace(Some(glib::timeout_add_local_once(Duration::from_secs(3), move || {
                    slot.take();
                    if let Some(v) = weak.upgrade() {
                        v.set_running(false);
                    }
                })));
            }
        }
        glib::ControlFlow::Continue
    };
    changed(&audio.state());
    audio.connect_changed(changed);
}

// The same scene runs on the desktop, in the carousel and in both kinds
// of thumbnail. All coordinates belong to the original print, never to DP-1.
#[derive(Clone, Copy, Debug)]
struct Fit {
    x: f32,
    y: f32,
    scale: f32,
}

impl Fit {
    fn new((w, h): (f32, f32), (iw, ih): (f32, f32), fit: gtk::ContentFit) -> Self {
        let (sx, sy) = (w / iw, h / ih);
        let scale = if fit == gtk::ContentFit::Contain { sx.min(sy) } else { sx.max(sy) };
        Self { x: (w - iw * scale) * 0.5, y: (h - ih * scale) * 0.5, scale }
    }

    fn apply(self, snap: &gtk::Snapshot) {
        snap.translate(&graphene::Point::new(self.x, self.y));
        snap.scale(self.scale, self.scale);
    }
}

pub(super) struct Wall {
    design: &'static album::Design,
    fit: gtk::ContentFit,
    strip: Option<Strip>,
    ink: Option<gdk::MemoryTexture>,
    music: Cell<motion::Music>,
}

impl Wall {
    async fn prepare(design: &'static album::Design, fit: gtk::ContentFit, size: (i32, i32, i32), desktop: bool) -> Option<Self> {
        let strip = if design.file == FILE {
            let place = Fit::new((size.0 as f32, size.1 as f32), (W as f32, H as f32), fit);
            let scale = if desktop {
                let s = Fit::new(
                    ((size.0 * size.2) as f32, (size.1 * size.2) as f32),
                    (W as f32, H as f32),
                    gtk::ContentFit::Cover,
                )
                .scale;
                GPU_SCALE.with(|c| c.set(s));
                s
            } else {
                let cached = GPU_SCALE.with(Cell::get);
                if cached > 0. {
                    cached
                } else {
                    Fit::new(
                        ((size.0 * size.2) as f32, (size.1 * size.2) as f32),
                        (W as f32, H as f32),
                        gtk::ContentFit::Cover,
                    )
                    .scale
                }
            };
            let path = style::styles_dir().join(FILE);
            let raw = gio::spawn_blocking(move || atlas::load_or_build(&path, scale)).await.ok()??;
            Some(Strip::new(raw, size.0, place))
        } else {
            None
        };
        let ink = if let Some(select) = design.trace {
            let path = style::styles_dir().join(design.file);
            let width = (size.0 * size.2).clamp(800, 1800);
            let (w, h, bytes) = gio::spawn_blocking(move || {
                let image = Pixbuf::from_file_at_scale(&path, width, -1, true)
                    .map_err(|e| log::warn!("frequency: {}: {e}", path.display()))
                    .ok()?;
                let (w, h) = (image.width(), image.height());
                let data = image.read_pixel_bytes();
                let mut pixels = Vec::with_capacity((w * h) as usize);
                for row in data.chunks(image.rowstride() as usize) {
                    for px in row.chunks_exact(image.n_channels() as usize).take(w as usize) {
                        pixels.push(select([px[0].into(), px[1].into(), px[2].into()]).clamp(0, 255) as u8);
                    }
                }
                (pixels.len() == (w * h) as usize).then(|| (w, h, glib::Bytes::from_owned(pixels)))
            })
            .await
            .ok()??;
            Some(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::A8, &bytes, w as usize))
        } else {
            None
        };
        Some(Self { design, fit, strip, ink, music: Cell::default() })
    }

    pub(super) fn advance(&self, bins: &[f64; BANDS], dt: f32) {
        let mut m = self.music.get();
        m.advance(bins, dt);
        self.music.set(m);
    }

    pub(super) fn match_phase(&self, active: &Self) {
        self.music.set(active.music.get());
    }

    pub(super) fn quiet(&self) {
        let mut m = self.music.get();
        m.quiet();
        self.music.set(m);
    }

    pub(super) fn realize(&self, renderer: Option<&gsk::Renderer>) {
        if let Some(strip) = &self.strip {
            strip.upload(renderer);
        }
    }

    pub(super) fn snapshot(&self, snap: &gtk::Snapshot, size: (f32, f32), levels: &[f32; BANDS]) {
        let (w, h) = self.design.size;
        let fit = Fit::new(size, (w as f32, h as f32), self.fit);
        let m = self.music.get();
        thread_local! { static ORIGIN: std::time::Instant = std::time::Instant::now(); }
        let t = ORIGIN.with(|start| start.elapsed().as_secs_f32());
        let clip = graphene::Rect::new(
            fit.x.max(0.),
            fit.y.max(0.),
            (w as f32 * fit.scale).min(size.0),
            (h as f32 * fit.scale).min(size.1),
        );
        snap.push_clip(&clip);
        snap.save();
        fit.apply(snap);
        if let Some(strip) = &self.strip {
            if strip.gpu.borrow().is_none() {
                strip.upload(None);
            }
            if let Some(gpu) = strip.gpu.borrow().as_ref() {
                let vis_y = (
                    (-fit.y / fit.scale) - 48.,
                    ((size.1 - fit.y) / fit.scale) + 48.,
                );
                strip.snapshot_pack(snap, gpu, t, m, levels, vis_y);
            }
        }
        if self.strip.is_none() || m.energy() > 0. {
            let unit = w as f32 / 1000.;
            snap.scale(unit, unit);
            (self.design.paint)(&paint::Frame { snap, m, t, h: h as f32 / unit, ink: self.ink.as_ref(), levels });
        }
        snap.restore();
        snap.pop();
    }
}

fn content(shell: &Shell, parent: &gtk::Box, wall: Wall, desktop: bool) {
    let view = Cava::wallpaper(wall);
    view.widget().set_vexpand(true);
    if desktop {
        view.observe_desktop(shell);
    }
    listen(shell, &view);
    parent.append(view.widget());
    parent.connect_destroy(move |_| view.set_running(false));
}

pub(in crate::features) fn preview(shell: &Shell, path: &Path, fit: gtk::ContentFit) -> gtk::Widget {
    let parent = gtk::Box::builder().can_target(false).hexpand(true).vexpand(true).build();
    let Some(design) = design(path) else { return parent.upcast() };
    // Only build the masks for the poster that actually becomes visible.
    let (s, started) = (shell.clone(), Cell::new(false));
    parent.connect_map(move |parent| {
        if started.replace(true) {
            return;
        }
        let (s, weak) = (s.clone(), parent.downgrade());
        glib::spawn_future_local(async move {
            if let Some(wall) = Wall::prepare(design, fit, (1024, 546, 1), false).await
                && let Some(parent) = weak.upgrade()
            {
                content(&s, &parent, wall, false);
            }
        });
    });
    parent.upcast()
}

#[derive(Default)]
struct Outputs(RefCell<Vec<Rc<Output>>>);

struct Output {
    screen: gdk::Monitor,
    watcher: RefCell<Option<gio::FileMonitor>>,
    geometry: RefCell<Option<glib::SignalHandlerId>>,
    window: RefCell<Option<(&'static str, gtk::Window)>>,
    handoff: RefCell<Option<cava::Handoff>>,
    generation: Cell<u64>,
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(id) = self.geometry.take() {
            self.screen.disconnect(id);
        }
        if let Some((_, window)) = self.window.take() {
            window.destroy();
        }
    }
}

impl Output {
    fn watch(shell: &Shell, screen: gdk::Monitor) -> Rc<Self> {
        let output = Rc::new(Self {
            screen,
            watcher: RefCell::default(),
            geometry: RefCell::default(),
            window: RefCell::default(),
            handoff: RefCell::default(),
            generation: Cell::default(),
        });
        let (s, weak) = (shell.clone(), Rc::downgrade(&output));
        output.geometry.replace(Some(output.screen.connect_geometry_notify(move |_| {
            if let Some(out) = weak.upgrade() {
                let _feed = cava::handoff();
                if let Some((_, window)) = out.window.take() {
                    window.destroy();
                }
                out.update(&s, 0);
            }
        })));
        output.update(shell, 32);
        output
    }

    fn update(self: &Rc<Self>, shell: &Shell, attempts: u8) {
        let connector = self.screen.connector();
        let shared = glib::find_program_in_path("awww").is_none();
        let entry = style::wallpaper_entry(connector.as_deref()).filter(|(path, _)| {
            shared || connector.as_deref().is_none_or(|name| path.file_name().is_some_and(|n| n == name))
        });
        let ticket = self.generation.get().wrapping_add(1);
        self.generation.set(ticket);
        if self.watcher.borrow().is_none() {
            if let Some((file, _)) = &entry
                && let Ok(watcher) =
                    gio::File::for_path(file).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                let (weak, s) = (Rc::downgrade(self), shell.clone());
                watcher.connect_changed(move |_, _, _, _| {
                    if let Some(out) = weak.upgrade() {
                        out.update(&s, 0);
                    }
                });
                self.watcher.replace(Some(watcher));
            } else if attempts > 0 {
                let (weak, s) = (Rc::downgrade(self), shell.clone());
                glib::timeout_add_local_once(Duration::from_millis(250), move || {
                    if let Some(out) = weak.upgrade() {
                        out.update(&s, attempts - 1);
                    }
                });
            }
        }
        let next = entry.and_then(|(_, image)| design(&image));
        if self.window.borrow().as_ref().map(|(file, _)| *file) == next.map(|d| d.file) {
            self.handoff.take();
            return;
        }
        self.handoff.replace(next.and_then(|_| cava::handoff()));
        if let Some((_, window)) = self.window.take() {
            window.destroy();
        }
        let Some(design) = next else { return };
        // On a theme change awww can still report the outgoing print.
        // Let the file watcher supersede that request before decoding it.
        let stale = attempts > 0 && shell.style().meta().background().is_some_and(|p| !p.ends_with(design.file));
        let (weak, shell) = (Rc::downgrade(self), shell.clone());
        glib::spawn_future_local(async move {
            // Coalesce file events, then decode during the circular reveal.
            let start = std::time::Instant::now();
            glib::timeout_future(Duration::from_millis(if stale { 460 } else { 60 })).await;
            let Some(screen) = weak.upgrade().filter(|o| o.generation.get() == ticket).map(|o| o.screen.clone()) else {
                return;
            };
            let wall = Wall::prepare(design, gtk::ContentFit::Cover, output_size(&screen), true).await;
            if attempts == 0
                && let Some(left) = Duration::from_millis(460).checked_sub(start.elapsed())
            {
                glib::timeout_future(left).await;
            }
            let Some(output) = weak.upgrade().filter(|o| o.generation.get() == ticket) else { return };
            let _feed = output.handoff.take();
            let Some(wall) = wall else {
                log::warn!("frequency: could not read {}", design.file);
                return;
            };
            let child = gtk::Box::builder().can_target(false).build();
            content(&shell, &child, wall, true);
            let fade = crate::anim::Anim::new(&child, 0., crate::anim::Motion::Calm);
            let weak = child.downgrade();
            fade.connect_update(move |opacity| {
                if let Some(widget) = weak.upgrade() {
                    widget.set_opacity(opacity.clamp(0., 1.));
                }
            });
            child.set_opacity(0.);
            child.connect_map(move |_| fade.animate_to(1.));
            let window = winter::layer_window(shell.app(), &output.screen, "yamato-frequency", &child);
            window.add_css_class("yamato-frequency");
            // swaybg creates a fresh background surface after every restart.
            // Keep the strip above it, still below all application windows.
            window.set_layer(if shared { Layer::Bottom } else { Layer::Background });
            window.set_exclusive_zone(-1);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(edge, true);
            }
            window.present();
            output.window.replace(Some((design.file, window)));
            log::debug!("frequency: {} · {:?}", design.file, output_size(&screen));
        });
    }
}

pub(in crate::features) fn refresh(shell: &Shell) {
    let Some(outputs) = shell.get::<Outputs>() else { return };
    if shell.style().meta().live() || !crate::anim::motion().enabled || glib::find_program_in_path("cava").is_none() {
        outputs.0.borrow_mut().clear();
        return;
    }
    // Reserve the playing feed on the new outputs before dropping the old ones.
    outputs.0.replace(shell.monitors().into_iter().map(|m| Output::watch(shell, m)).collect());
}

pub(in crate::features) fn init(shell: &Shell) {
    shell.provide(Rc::new(Outputs::default()));
    refresh(shell);
    let s = shell.clone();
    shell.style().connect_changed(move |_| {
        refresh(&s);
        glib::ControlFlow::Continue
    });
    let s = shell.clone();
    shell.display().monitors().connect_items_changed(move |_, _, _, _| refresh(&s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_print_has_one_correctly_sized_design() {
        use std::collections::BTreeSet;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("styles");
        let mut files = BTreeSet::new();
        for theme in std::fs::read_dir(&root).unwrap().flatten() {
            let walls = theme.path().join("walls");
            if !walls.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(&walls).unwrap().flatten() {
                if entry.path().is_file() {
                    files.insert(entry.path());
                }
            }
        }
        assert_eq!(files.len(), album::PRINTS.len());
        for design in album::PRINTS {
            let path = root.join(design.file);
            assert!(files.remove(&path), "duplicate or missing {}", design.file);
            assert!(!design.motif.is_empty());
            let (_, w, h) = Pixbuf::file_info(&path).unwrap();
            assert_eq!(design.size, (w, h), "wrong registration for {}", design.file);
        }
        assert!(files.is_empty());
    }

    #[test]
    fn light_and_spectrum_remain_registered_in_previews_and_on_both_displays() {
        for (w, h) in [(2560, 1080), (1920, 1200), (3840, 2160), (1024, 546), (663, 272), (700, 394)] {
            let (w, h) = (w as f32, h as f32);
            let (iw, ih) = (W as f32, H as f32);
            for fit in [gtk::ContentFit::Contain, gtk::ContentFit::Cover] {
                let r = Fit::new((w, h), (iw, ih), fit);
                assert!((2. * r.x + r.scale * iw - w).abs() < 0.001);
                assert!((2. * r.y + r.scale * ih - h).abs() < 0.001);
                assert!(r.x.abs().min(r.y.abs()) < 0.001);
                if fit == gtk::ContentFit::Contain {
                    assert!(r.x >= -0.001 && r.y >= -0.001);
                } else {
                    assert!(r.x <= 0.001 && r.y <= 0.001);
                }
            }
        }
    }

    #[test]
    fn strip_tracks_a_centered_cover_crop() {
        let cover = |w: f32, h: f32| Fit::new((w, h), (W as f32, H as f32), gtk::ContentFit::Cover);
        let p = cover(2560., 1080.);
        let horizon = |p: Fit| p.y + TOP as f32 * p.scale;
        assert_eq!(horizon(p).floor() as i32, 646);
        assert!(p.x.abs() < 0.001);
        for (w, h) in [(1920., 1080.), (3440., 1440.), (1280., 720.), (3840., 2160.), (1080., 1920.)] {
            let p = cover(w, h);
            assert!(p.x <= 0.01);
            assert!(horizon(p) > h / 2.);
            assert!((horizon(p) - h * 0.5 - 170. * p.scale).abs() < 0.01);
        }
    }

    #[test]
    fn foreground_does_not_let_light_through() {
        assert!(!behind(2525, 1365, [129, 224, 156]));
        assert!(!behind(3135, 1336, [249, 234, 201]));
        assert!(!behind(3020, 1462, [249, 249, 249]));
        assert!(behind(3339, 1277, [248, 227, 82]));
        assert!(behind(219, 1305, [249, 247, 156]));
        assert!(behind(459, 1305, [233, 236, 205]));
        assert!(!behind(1500, 1400, [246, 255, 230]));
        assert!(!behind(1758, 1360, [247, 253, 234]));
        assert!(behind(2860, 1283, [52, 47, 8]));
    }
}
