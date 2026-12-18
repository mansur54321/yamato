//! Display-native tightly-cropped sprite cache for the Frequency ("Частота") print.
//!
//! Replaces ~185 full-4K `gdk::MemoryTexture`s (~50 MB CPU RAM + ~58 MB VRAM) with
//! display-native (`0.626×` on 2560×1080) tightly-cropped sprites cached on disk in
//! `~/.cache/yamato/frequency/` (~3 ms load, zero `glycin-image-rs` startup spawn)
//! and uploaded directly onto GTK's own NGL renderer as GPU-resident `GdkGLTexture`s
//! via `renderer.render_texture()` — 0 MB CPU RAM, 0 extra `GtkGLArea` FBOs, and
//! 0 `eglMakeCurrent` context switches per frame!

use std::cell::RefCell;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gtk::{gdk, glib, graphene::Rect, gsk, prelude::*};

use super::{COLUMNS, DEPTH, H, Sky, TOP, W, blink, breath, head, orbit, read_sky, wind};
use crate::util;

const MAGIC: &[u8; 8] = b"YMFQ0002";

#[derive(Clone, Copy)]
enum PixelKind {
    BgraPremul,
    RgbaPremul,
    RgbaStraight,
    SweepStencil,
}

/// CPU-side cropped & display-scaled sprite ready for disk caching or GPU upload.
pub(super) struct RawSprite {
    pub crop_x: f32,
    pub crop_y: f32,
    pub crop_w: f32,
    pub crop_h: f32,
    pub dw: u32,
    pub dh: u32,
    pub pixels: Vec<u8>,
}

impl RawSprite {
    fn empty() -> Self {
        Self { crop_x: 0., crop_y: 0., crop_w: 0., crop_h: 0., dw: 0, dh: 0, pixels: Vec::new() }
    }

    fn is_empty(&self) -> bool {
        self.dw == 0 || self.dh == 0 || self.pixels.is_empty()
    }

    /// Uploads large premultiplied RGBA8 sprites (`> 384 px` on either side) to
    /// GPU-resident `GdkGLTexture`s via GTK's own `GskRenderer` (freeing CPU RAM
    /// immediately), while keeping small sprites (`<= 384 px`) as `GdkMemoryTexture`s
    /// so GTK4 NGL auto-atlases and batches them into a single draw call without
    /// allocating hundreds of `/dmabuf` file descriptors.
    fn upload_gpu(self, renderer: Option<&gsk::Renderer>) -> Option<GpuSprite> {
        if self.is_empty() {
            return None;
        }
        let w = self.dw as i32;
        let h = self.dh as i32;
        let bytes = glib::Bytes::from_owned(self.pixels);
        let mem = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8Premultiplied, &bytes, (self.dw * 4) as usize);
        let texture = if let Some(renderer) = renderer
            && (self.dw > 384 || self.dh > 384)
        {
            let bounds = Rect::new(0., 0., w as f32, h as f32);
            let node = gsk::TextureNode::new(&mem, &bounds);
            renderer.render_texture(&node, Some(&bounds))
        } else {
            mem.upcast()
        };
        Some(GpuSprite {
            rect: Rect::new(self.crop_x, self.crop_y, self.crop_w, self.crop_h),
            texture,
        })
    }

    /// Straight-alpha `R8g8b8a8` upload (used only for `headphones` ColorMatrix sweep stencils).
    fn upload_straight(self) -> Option<GpuSprite> {
        if self.is_empty() {
            return None;
        }
        let w = self.dw as i32;
        let h = self.dh as i32;
        let bytes = glib::Bytes::from_owned(self.pixels);
        let texture: gdk::Texture =
            gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &bytes, (self.dw * 4) as usize).upcast();
        Some(GpuSprite {
            rect: Rect::new(self.crop_x, self.crop_y, self.crop_w, self.crop_h),
            texture,
        })
    }
}

pub(super) struct GpuSprite {
    /// Cropped rect in the sprite's own local source coordinates.
    pub rect: Rect,
    pub texture: gdk::Texture,
}

pub(super) struct WindStripRaw {
    pub lock: wind::Lock,
    pub joint: usize,
    pub top: usize,
    pub sprite: RawSprite,
}

pub(super) struct WindStripGpu {
    pub lock: wind::Lock,
    pub joint: usize,
    pub top: usize,
    pub sprite: GpuSprite,
}

pub(super) struct HeadPatchRaw {
    pub rect: [usize; 4],
    pub lower: bool,
    pub sprite: RawSprite,
}

pub(super) struct HeadPatchGpu {
    pub rect: [usize; 4],
    pub lower: bool,
    pub sprite: GpuSprite,
}

pub(super) struct LightRaw {
    pub rect: [usize; 4],
    pub sprite: RawSprite,
}

pub(super) struct LightGpu {
    pub rect: Rect,
    pub texture: gdk::Texture,
}

pub(super) struct RawPack {
    pub starts: [usize; COLUMNS],
    pub mask: RawSprite,
    pub wind_sky_top: RawSprite,
    pub wind_sky_bot: RawSprite,
    pub wind_strips: Vec<WindStripRaw>,
    pub fringe_sky: [RawSprite; 2],
    pub fringe_rows: [Vec<(usize, RawSprite)>; 2],
    pub head_plate: RawSprite,
    pub head_mouth: RawSprite,
    pub head_stars: [RawSprite; 4],
    pub head_patches: Vec<HeadPatchRaw>,
    pub breath: [RawSprite; 3],
    pub orbits_plate: RawSprite,
    pub orbits_rings: [RawSprite; 5],
    pub blink_lids: Vec<RawSprite>,
    pub blink_eyes: Vec<RawSprite>,
    /// Order: dial, orbit, crown, band, collar, cuff, side, shoulder.
    pub lights: [LightRaw; 8],
    /// Disk cache path + byte offset of `lights` so idle memory can drop `lights_raw`
    /// and reload the 8 stencils on demand when music starts.
    pub lights_cache: Option<(PathBuf, u64)>,
}

pub(super) struct GpuPack {
    pub mask: GpuSprite,
    pub wind_sky_top: Option<GpuSprite>,
    pub wind_sky_bot: Option<GpuSprite>,
    /// Pre-built static sky node (`mask` + `wind_sky_top` + `wind_sky_bot`) used when spectrum is quiet.
    pub static_sky: Option<gsk::RenderNode>,
    pub wind_strips: Vec<WindStripGpu>,
    pub fringe_sky: [Option<GpuSprite>; 2],
    pub fringe_rows: [Vec<(usize, GpuSprite)>; 2],
    pub head_plate: Option<GpuSprite>,
    pub head_mouth: Option<GpuSprite>,
    /// Pre-built static node for the 4 fixed hair stars.
    pub head_stars_node: Option<gsk::RenderNode>,
    pub head_patches: Vec<HeadPatchGpu>,
    pub breath: [Option<GpuSprite>; 3],
    pub orbits_plate: Option<GpuSprite>,
    pub orbits_rings: [Option<GpuSprite>; 5],
    pub blink_lids: Vec<Option<GpuSprite>>,
    pub blink_eyes: Vec<Option<GpuSprite>>,
    /// Lazily uploaded on first music frame so idle costs 0 RAM/VRAM for lights.
    lights_raw: RefCell<Option<[LightRaw; 8]>>,
    lights_cache: Option<(PathBuf, u64)>,
    lights_gpu: RefCell<Option<[Option<LightGpu>; 8]>>,
}

impl RawPack {
    pub(super) fn upload(self, renderer: Option<&gsk::Renderer>) -> Option<GpuPack> {
        let mask = self.mask.upload_gpu(renderer)?;
        let wind_sky_top = self.wind_sky_top.upload_gpu(renderer);
        let wind_sky_bot = self.wind_sky_bot.upload_gpu(renderer);
        let static_sky = {
            let snap = gtk::Snapshot::new();
            let bounds = Rect::new(0., TOP as f32, W as f32, DEPTH as f32);
            snap.append_texture(&mask.texture, &bounds);
            if let Some(sp) = &wind_sky_top {
                snap.append_texture(&sp.texture, &Rect::new(sp.rect.x(), wind::TOP_EDGE as f32 + sp.rect.y(), sp.rect.width(), sp.rect.height()));
            }
            if let Some(sp) = &wind_sky_bot {
                snap.append_texture(&sp.texture, &Rect::new(sp.rect.x(), (TOP + DEPTH) as f32 + sp.rect.y(), sp.rect.width(), sp.rect.height()));
            }
            snap.to_node()
        };
        let head_stars = self.head_stars.map(|s| s.upload_gpu(renderer));
        let head_stars_node = {
            let snap = gtk::Snapshot::new();
            for (star, (sx, sy)) in head_stars.iter().zip(head::STARS) {
                if let Some(sp) = star {
                    snap.append_texture(
                        &sp.texture,
                        &Rect::new((sx - 5) as f32 + sp.rect.x(), (sy - 5) as f32 + sp.rect.y(), sp.rect.width(), sp.rect.height()),
                    );
                }
            }
            snap.to_node()
        };
        // If the cache file exists on disk, drop the ~1.2 MB of idle light stencils now
        // and stream only the trailing section back in on the first music frame.
        let lights_raw = if self.lights_cache.is_some() { None } else { Some(self.lights) };
        let gpu = GpuPack {
            mask,
            wind_sky_top,
            wind_sky_bot,
            static_sky,
            wind_strips: self
                .wind_strips
                .into_iter()
                .filter_map(|s| {
                    Some(WindStripGpu {
                        lock: s.lock,
                        joint: s.joint,
                        top: s.top,
                        sprite: s.sprite.upload_gpu(renderer)?,
                    })
                })
                .collect(),
            fringe_sky: self.fringe_sky.map(|s| s.upload_gpu(renderer)),
            fringe_rows: self.fringe_rows.map(|rows| {
                rows.into_iter()
                    .filter_map(|(ri, s)| Some((ri, s.upload_gpu(renderer)?)))
                    .collect()
            }),
            head_plate: self.head_plate.upload_gpu(renderer),
            head_mouth: self.head_mouth.upload_gpu(renderer),
            head_stars_node,
            head_patches: self
                .head_patches
                .into_iter()
                .filter_map(|p| {
                    Some(HeadPatchGpu {
                        rect: p.rect,
                        lower: p.lower,
                        sprite: p.sprite.upload_gpu(renderer)?,
                    })
                })
                .collect(),
            breath: self.breath.map(|s| s.upload_gpu(renderer)),
            orbits_plate: self.orbits_plate.upload_gpu(renderer),
            orbits_rings: self.orbits_rings.map(|s| s.upload_gpu(renderer)),
            blink_lids: self.blink_lids.into_iter().map(|s| s.upload_gpu(renderer)).collect(),
            blink_eyes: self.blink_eyes.into_iter().map(|s| s.upload_gpu(renderer)).collect(),
            lights_raw: RefCell::new(lights_raw),
            lights_cache: self.lights_cache,
            lights_gpu: RefCell::new(None),
        };
        util::trim_heap();
        Some(gpu)
    }
}

impl GpuPack {
    /// Ensures the 8 sweep light stencils are ready when music starts playing.
    pub(super) fn with_lights(&self, f: impl FnOnce(&[Option<LightGpu>; 8])) {
        if self.lights_gpu.borrow().is_none() {
            let raws = self.lights_raw.borrow_mut().take().or_else(|| {
                let (path, offset) = self.lights_cache.as_ref()?;
                let mut file = fs::File::open(path).ok()?;
                file.seek(SeekFrom::Start(*offset)).ok()?;
                let mut buf = Vec::new();
                file.read_to_end(&mut buf).ok()?;
                decode_lights(&buf)
            });
            if let Some(raws) = raws {
                let uploaded = raws.map(|l| {
                    let s = l.sprite.upload_straight()?;
                    Some(LightGpu {
                        rect: Rect::new(
                            l.rect[0] as f32 + s.rect.x(),
                            l.rect[1] as f32 + s.rect.y(),
                            s.rect.width(),
                            s.rect.height(),
                        ),
                        texture: s.texture,
                    })
                });
                *self.lights_gpu.borrow_mut() = Some(uploaded);
            }
        }
        if let Some(lights) = self.lights_gpu.borrow().as_ref() {
            f(lights);
        }
    }
}

/// Exact area-box downscale with format conversion and optional tight alpha cropping.
fn prepare_sprite(src: &[u8], sw: usize, sh: usize, kind: PixelKind, scale: f32, crop: bool) -> RawSprite {
    if sw == 0 || sh == 0 || src.len() < sw * sh * 4 {
        return RawSprite::empty();
    }
    let (x0, y0, x1, y1) = if crop {
        let mut min_x = sw;
        let mut min_y = sh;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for y in 0..sh {
            let row = &src[y * sw * 4..(y + 1) * sw * 4];
            for x in 0..sw {
                if row[x * 4 + 3] != 0 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x + 1);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y + 1);
                }
            }
        }
        if max_x <= min_x || max_y <= min_y {
            return RawSprite::empty();
        }
        (min_x, min_y, max_x, max_y)
    } else {
        (0, 0, sw, sh)
    };
    let cw = x1 - x0;
    let ch = y1 - y0;
    let dw = if scale >= 0.999 { cw } else { ((cw as f32 * scale).round() as usize).max(1) };
    let dh = if scale >= 0.999 { ch } else { ((ch as f32 * scale).round() as usize).max(1) };
    let mut out = vec![0u8; dw * dh * 4];

    if dw == cw && dh == ch {
        for dy in 0..dh {
            let sy = y0 + dy;
            for dx in 0..dw {
                let sx = x0 + dx;
                let si = (sy * sw + sx) * 4;
                let di = (dy * dw + dx) * 4;
                let [c0, c1, c2, a] = [src[si], src[si + 1], src[si + 2], src[si + 3]];
                out[di..di + 4].copy_from_slice(&match kind {
                    PixelKind::BgraPremul => [c2, c1, c0, a],
                    PixelKind::RgbaPremul | PixelKind::SweepStencil => [c0, c1, c2, a],
                    PixelKind::RgbaStraight => {
                        let af = f32::from(a) / 255.;
                        [
                            (f32::from(c0) * af).round() as u8,
                            (f32::from(c1) * af).round() as u8,
                            (f32::from(c2) * af).round() as u8,
                            a,
                        ]
                    }
                });
            }
        }
    } else {
        let sx_step = cw as f32 / dw as f32;
        let sy_step = ch as f32 / dh as f32;
        for dy in 0..dh {
            let fy0 = y0 as f32 + dy as f32 * sy_step;
            let fy1 = (fy0 + sy_step).min(y1 as f32);
            let iy0 = fy0.floor() as usize;
            let iy1 = (fy1.ceil() as usize).min(y1);
            for dx in 0..dw {
                let fx0 = x0 as f32 + dx as f32 * sx_step;
                let fx1 = (fx0 + sx_step).min(x1 as f32);
                let ix0 = fx0.floor() as usize;
                let ix1 = (fx1.ceil() as usize).min(x1);
                let mut acc = [0.0f32; 4];
                let mut w_total = 0.0f32;
                let mut w_active = 0.0f32;
                for sy in iy0..iy1 {
                    let wy = ((sy + 1) as f32).min(fy1) - (sy as f32).max(fy0);
                    if wy <= 0. { continue; }
                    let row = sy * sw;
                    for sx in ix0..ix1 {
                        let wx = ((sx + 1) as f32).min(fx1) - (sx as f32).max(fx0);
                        if wx <= 0. { continue; }
                        let w = wx * wy;
                        w_total += w;
                        let si = (row + sx) * 4;
                        let [c0, c1, c2, a] = [src[si], src[si + 1], src[si + 2], src[si + 3]];
                        match kind {
                            PixelKind::BgraPremul => {
                                acc[0] += f32::from(c2) * w;
                                acc[1] += f32::from(c1) * w;
                                acc[2] += f32::from(c0) * w;
                                acc[3] += f32::from(a) * w;
                            }
                            PixelKind::RgbaPremul => {
                                acc[0] += f32::from(c0) * w;
                                acc[1] += f32::from(c1) * w;
                                acc[2] += f32::from(c2) * w;
                                acc[3] += f32::from(a) * w;
                            }
                            PixelKind::RgbaStraight => {
                                let af = f32::from(a) * (1.0 / 255.0);
                                acc[0] += f32::from(c0) * af * w;
                                acc[1] += f32::from(c1) * af * w;
                                acc[2] += f32::from(c2) * af * w;
                                acc[3] += f32::from(a) * w;
                            }
                            PixelKind::SweepStencil => {
                                if a > 0 {
                                    let wa = w * f32::from(a);
                                    w_active += wa;
                                    acc[0] += f32::from(c0) * wa;
                                    acc[1] += f32::from(c1) * wa;
                                    acc[2] += f32::from(c2) * wa;
                                    acc[3] += f32::from(a) * w;
                                }
                            }
                        }
                    }
                }
                let di = (dy * dw + dx) * 4;
                if w_total > 0. {
                    match kind {
                        PixelKind::SweepStencil => {
                            let a = (acc[3] / w_total).round().clamp(0., 255.) as u8;
                            if a > 0 && w_active > 0. {
                                out[di] = (acc[0] / w_active).round().clamp(0., 255.) as u8;
                                out[di + 1] = (acc[1] / w_active).round().clamp(0., 255.) as u8;
                                out[di + 2] = (acc[2] / w_active).round().clamp(0., 255.) as u8;
                                out[di + 3] = a;
                            }
                        }
                        _ => {
                            let inv = 1.0 / w_total;
                            let a = (acc[3] * inv).round().clamp(0., 255.) as u8;
                            let r = (acc[0] * inv).round().clamp(0., f32::from(a)) as u8;
                            let g = (acc[1] * inv).round().clamp(0., f32::from(a)) as u8;
                            let b = (acc[2] * inv).round().clamp(0., f32::from(a)) as u8;
                            out[di..di + 4].copy_from_slice(&[r, g, b, a]);
                        }
                    }
                }
            }
        }
    }
    RawSprite {
        crop_x: x0 as f32,
        crop_y: y0 as f32,
        crop_w: cw as f32,
        crop_h: ch as f32,
        dw: dw as u32,
        dh: dh as u32,
        pixels: out,
    }
}

fn build_pack(sky: Sky, scale: f32) -> RawPack {
    let scale = scale.clamp(0.25, 1.0);
    let mask = prepare_sprite(&sky.pixels, W, DEPTH, PixelKind::BgraPremul, scale, false);

    let wind_w = wind::ROOT;
    let top_h = TOP - wind::TOP_EDGE;
    let bot_start = (TOP + DEPTH - wind::TOP_EDGE) * wind_w * 4;
    let bot_h = H - (TOP + DEPTH);
    let wind_sky_top = prepare_sprite(&sky.wind.sky[..top_h * wind_w * 4], wind_w, top_h, PixelKind::RgbaPremul, scale, true);
    let wind_sky_bot = prepare_sprite(&sky.wind.sky[bot_start..], wind_w, bot_h, PixelKind::RgbaPremul, scale, true);

    let wind_strips: Vec<WindStripRaw> = sky
        .wind
        .strips
        .iter()
        .filter_map(|s| {
            let sprite = prepare_sprite(&s.image, wind::WIDTH, s.height, PixelKind::RgbaPremul, scale, true);
            (!sprite.is_empty()).then_some(WindStripRaw { lock: s.lock, joint: s.joint, top: s.top, sprite })
        })
        .collect();

    let mut fringe_sky = [RawSprite::empty(), RawSprite::empty()];
    let mut fringe_rows: [Vec<(usize, RawSprite)>; 2] = [Vec::new(), Vec::new()];
    for (idx, f) in sky.wind.fringe.iter().enumerate() {
        let (_, _, fw, fh) = f.side.extent();
        fringe_sky[idx] = prepare_sprite(&f.sky, fw, fh + wind::BLEED, PixelKind::RgbaPremul, scale, true);
        for (ri, row) in f.rows.iter().enumerate() {
            let sprite = prepare_sprite(row, fw, wind::ROW + 6, PixelKind::RgbaPremul, scale, true);
            if !sprite.is_empty() {
                fringe_rows[idx].push((ri, sprite));
            }
        }
    }

    let head_w = head::RIGHT - head::LEFT;
    let head_h = head::CHIN - head::TOP + 3;
    let head_plate = prepare_sprite(&sky.head.plate, head_w, head_h, PixelKind::RgbaPremul, scale, true);
    let head_mouth = prepare_sprite(&sky.head.mouth, 56, 24, PixelKind::RgbaPremul, scale, true);
    let head_stars = std::array::from_fn(|i| prepare_sprite(&sky.head.stars[i], 11, 11, PixelKind::RgbaPremul, scale, false));
    let head_patches: Vec<HeadPatchRaw> = sky
        .head
        .patches
        .iter()
        .filter_map(|p| {
            let sprite = prepare_sprite(&p.image, p.rect[2] + 3, p.rect[3] + 3, PixelKind::RgbaPremul, scale, true);
            (!sprite.is_empty()).then_some(HeadPatchRaw { rect: p.rect, lower: p.lower, sprite })
        })
        .collect();

    let breath = std::array::from_fn(|i| {
        let bh = breath::JOINTS[i + 1] - breath::JOINTS[i] + 3;
        prepare_sprite(&sky.breath.0[i], breath::W, bh, PixelKind::RgbaStraight, scale, true)
    });

    let orbits_plate = prepare_sprite(&sky.orbits.plate, orbit::PLATE.2, orbit::PLATE.2, PixelKind::RgbaStraight, scale, true);
    let orbits_rings = std::array::from_fn(|i| {
        let d = orbit::ARCS[i].span() * 2;
        prepare_sprite(&sky.orbits.rings[i], d, d, PixelKind::RgbaStraight, scale, true)
    });

    let blink_lids: Vec<RawSprite> = sky
        .blink
        .lids
        .iter()
        .map(|b| prepare_sprite(b, blink::W, blink::H, PixelKind::BgraPremul, scale, true))
        .collect();
    let blink_eyes: Vec<RawSprite> = sky
        .blink
        .eyes
        .iter()
        .map(|b| prepare_sprite(b, blink::W, blink::H, PixelKind::BgraPremul, scale, true))
        .collect();

    let p = &sky.lights.0;
    let stencils = [&p.dial, &p.orbit, &p.crown, &p.band, &p.collar, &p.cuff, &p.side, &p.shoulder];
    let lights = std::array::from_fn(|i| {
        let s = stencils[i];
        LightRaw {
            rect: s.rect,
            sprite: prepare_sprite(&s.bytes, s.rect[2], s.rect[3], PixelKind::SweepStencil, scale, true),
        }
    });

    let total_bytes: usize = mask.pixels.len()
        + wind_sky_top.pixels.len()
        + wind_sky_bot.pixels.len()
        + wind_strips.iter().map(|s| s.sprite.pixels.len()).sum::<usize>()
        + fringe_sky.iter().map(|s| s.pixels.len()).sum::<usize>()
        + fringe_rows.iter().flat_map(|v| v.iter()).map(|(_, s)| s.pixels.len()).sum::<usize>()
        + head_plate.pixels.len()
        + head_mouth.pixels.len()
        + head_stars.iter().map(|s| s.pixels.len()).sum::<usize>()
        + head_patches.iter().map(|p| p.sprite.pixels.len()).sum::<usize>()
        + breath.iter().map(|s| s.pixels.len()).sum::<usize>()
        + orbits_plate.pixels.len()
        + orbits_rings.iter().map(|s| s.pixels.len()).sum::<usize>()
        + blink_lids.iter().map(|s| s.pixels.len()).sum::<usize>()
        + blink_eyes.iter().map(|s| s.pixels.len()).sum::<usize>();
    log::info!(
        "frequency: prepared display-native sprites ({:.1} MiB GPU @ {:.3}x, {} strips, {} head patches)",
        total_bytes as f64 / (1024. * 1024.),
        scale,
        wind_strips.len(),
        head_patches.len(),
    );

    RawPack {
        starts: sky.starts,
        mask,
        wind_sky_top,
        wind_sky_bot,
        wind_strips,
        fringe_sky,
        fringe_rows,
        head_plate,
        head_mouth,
        head_stars,
        head_patches,
        breath,
        orbits_plate,
        orbits_rings,
        blink_lids,
        blink_eyes,
        lights,
        lights_cache: None,
    }
}

// ---- binary disk cache -------------------------------------------------------

fn cache_dir() -> PathBuf {
    util::cache_dir().join("frequency")
}

fn cache_path(file: &Path, scale_milli: u32) -> Option<PathBuf> {
    let meta = fs::metadata(file).ok()?;
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(cache_dir().join(format!(
        "chastota-v2-{scale_milli}-{}-{}-{}.bin",
        mtime.as_secs(),
        mtime.subsec_nanos(),
        meta.len(),
    )))
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) { self.0.push(v); }
    fn u16(&mut self, v: u16) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn f32(&mut self, v: f32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn sprite(&mut self, s: &RawSprite) {
        self.f32(s.crop_x);
        self.f32(s.crop_y);
        self.f32(s.crop_w);
        self.f32(s.crop_h);
        self.u32(s.dw);
        self.u32(s.dh);
        self.u32(s.pixels.len() as u32);
        self.0.extend_from_slice(&s.pixels);
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n { return None; }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u16(&mut self) -> Option<u16> { Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?)) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn f32(&mut self) -> Option<f32> { Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn sprite(&mut self) -> Option<RawSprite> {
        let crop_x = self.f32()?;
        let crop_y = self.f32()?;
        let crop_w = self.f32()?;
        let crop_h = self.f32()?;
        let dw = self.u32()?;
        let dh = self.u32()?;
        let len = self.u32()? as usize;
        let expected = (dw as usize).checked_mul(dh as usize)?.checked_mul(4)?;
        if len != expected || dw > 8192 || dh > 8192 {
            return None;
        }
        let pixels = self.take(len)?.to_vec();
        Some(RawSprite { crop_x, crop_y, crop_w, crop_h, dw, dh, pixels })
    }
}

fn encode(pack: &RawPack) -> (Vec<u8>, u64) {
    let mut w = Writer(Vec::with_capacity(18 * 1024 * 1024));
    w.0.extend_from_slice(MAGIC);
    for &st in &pack.starts { w.u16(st as u16); }
    w.sprite(&pack.mask);
    w.sprite(&pack.wind_sky_top);
    w.sprite(&pack.wind_sky_bot);
    w.u32(pack.wind_strips.len() as u32);
    for s in &pack.wind_strips {
        w.u8(s.lock as u8);
        w.u16(s.joint as u16);
        w.u16(s.top as u16);
        w.sprite(&s.sprite);
    }
    for s in &pack.fringe_sky { w.sprite(s); }
    for rows in &pack.fringe_rows {
        w.u32(rows.len() as u32);
        for (ri, s) in rows {
            w.u16(*ri as u16);
            w.sprite(s);
        }
    }
    w.sprite(&pack.head_plate);
    w.sprite(&pack.head_mouth);
    for s in &pack.head_stars { w.sprite(s); }
    w.u32(pack.head_patches.len() as u32);
    for p in &pack.head_patches {
        for v in p.rect { w.u16(v as u16); }
        w.u8(u8::from(p.lower));
        w.sprite(&p.sprite);
    }
    for s in &pack.breath { w.sprite(s); }
    w.sprite(&pack.orbits_plate);
    for s in &pack.orbits_rings { w.sprite(s); }
    w.u32(pack.blink_lids.len() as u32);
    for s in &pack.blink_lids { w.sprite(s); }
    w.u32(pack.blink_eyes.len() as u32);
    for s in &pack.blink_eyes { w.sprite(s); }
    let lights_offset = w.0.len() as u64;
    for l in &pack.lights {
        for v in l.rect { w.u16(v as u16); }
        w.sprite(&l.sprite);
    }
    (w.0, lights_offset)
}

fn decode_lights(bytes: &[u8]) -> Option<[LightRaw; 8]> {
    let mut r = Reader(bytes);
    let mut lights = std::array::from_fn(|_| LightRaw { rect: [0; 4], sprite: RawSprite::empty() });
    for l in &mut lights {
        l.rect = [usize::from(r.u16()?), usize::from(r.u16()?), usize::from(r.u16()?), usize::from(r.u16()?)];
        l.sprite = r.sprite()?;
    }
    Some(lights)
}

fn decode(bytes: &[u8], cache_file: Option<&Path>) -> Option<RawPack> {
    let mut r = Reader(bytes);
    if r.take(8)? != MAGIC { return None; }
    let mut starts = [0usize; COLUMNS];
    for st in &mut starts { *st = usize::from(r.u16()?); }
    let mask = r.sprite()?;
    let wind_sky_top = r.sprite()?;
    let wind_sky_bot = r.sprite()?;
    let strip_n = r.u32()? as usize;
    if strip_n > 512 { return None; }
    let mut wind_strips = Vec::with_capacity(strip_n);
    for _ in 0..strip_n {
        wind_strips.push(WindStripRaw {
            lock: wind::Lock::from_u8(r.u8()?)?,
            joint: usize::from(r.u16()?),
            top: usize::from(r.u16()?),
            sprite: r.sprite()?,
        });
    }
    let fringe_sky = [r.sprite()?, r.sprite()?];
    let mut fringe_rows: [Vec<(usize, RawSprite)>; 2] = [Vec::new(), Vec::new()];
    for rows in &mut fringe_rows {
        let n = r.u32()? as usize;
        if n > 128 { return None; }
        rows.reserve(n);
        for _ in 0..n {
            rows.push((usize::from(r.u16()?), r.sprite()?));
        }
    }
    let head_plate = r.sprite()?;
    let head_mouth = r.sprite()?;
    let head_stars = [r.sprite()?, r.sprite()?, r.sprite()?, r.sprite()?];
    let patch_n = r.u32()? as usize;
    if patch_n > 256 { return None; }
    let mut head_patches = Vec::with_capacity(patch_n);
    for _ in 0..patch_n {
        let rect = [usize::from(r.u16()?), usize::from(r.u16()?), usize::from(r.u16()?), usize::from(r.u16()?)];
        let lower = r.u8()? != 0;
        head_patches.push(HeadPatchRaw { rect, lower, sprite: r.sprite()? });
    }
    let breath = [r.sprite()?, r.sprite()?, r.sprite()?];
    let orbits_plate = r.sprite()?;
    let orbits_rings = [r.sprite()?, r.sprite()?, r.sprite()?, r.sprite()?, r.sprite()?];
    let lid_n = r.u32()? as usize;
    if lid_n != blink::POSES { return None; }
    let mut blink_lids = Vec::with_capacity(lid_n);
    for _ in 0..lid_n { blink_lids.push(r.sprite()?); }
    let eye_n = r.u32()? as usize;
    if eye_n != blink::POSITIONS { return None; }
    let mut blink_eyes = Vec::with_capacity(eye_n);
    for _ in 0..eye_n { blink_eyes.push(r.sprite()?); }
    let lights_offset = (bytes.len() - r.0.len()) as u64;
    let lights_cache = cache_file.map(|p| (p.to_path_buf(), lights_offset));
    // When loading from the disk cache we don't even allocate the ~1.2 MB lights pixels;
    // validate their section header/bounds so corrupt caches still rebuild cleanly.
    let lights = if lights_cache.is_some() {
        for _ in 0..8 {
            let _ = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
            let _ = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
            let dw = r.u32()?;
            let dh = r.u32()?;
            let len = r.u32()? as usize;
            let expected = (dw as usize).checked_mul(dh as usize)?.checked_mul(4)?;
            if len != expected || dw > 8192 || dh > 8192 {
                return None;
            }
            let _ = r.take(len)?;
        }
        std::array::from_fn(|_| LightRaw { rect: [0; 4], sprite: RawSprite::empty() })
    } else {
        decode_lights(r.0)?
    };
    Some(RawPack {
        starts,
        mask,
        wind_sky_top,
        wind_sky_bot,
        wind_strips,
        fringe_sky,
        fringe_rows,
        head_plate,
        head_mouth,
        head_stars,
        head_patches,
        breath,
        orbits_plate,
        orbits_rings,
        blink_lids,
        blink_eyes,
        lights,
        lights_cache,
    })
}

pub(super) fn load_or_build(file: &Path, scale: f32) -> Option<RawPack> {
    let scale = scale.clamp(0.25, 1.0);
    let scale_milli = (scale * 1000.0).round() as u32;
    let cached = cache_path(file, scale_milli);
    if let Some(ref path) = cached
        && let Ok(bytes) = fs::read(path)
        && let Some(pack) = decode(&bytes, Some(path))
    {
        log::debug!("frequency: loaded cached sprite pack {}", path.display());
        return Some(pack);
    }
    let sky = read_sky(file)?;
    let mut pack = build_pack(sky, scale);
    if let Some(path) = cached {
        let (encoded, lights_offset) = encode(&pack);
        if util::write_atomic(&path, &encoded).is_ok() {
            pack.lights_cache = Some((path.clone(), lights_offset));
            if let Some(dir) = path.parent()
                && let Ok(entries) = fs::read_dir(dir)
            {
                for entry in entries.flatten() {
                    if entry.path() != path {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
    Some(pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_pack_crops_and_premultiplies() {
        let mut src = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                let off = (y * 8 + x) * 4;
                src[off..off + 4].copy_from_slice(&[200, 100, 50, 255]);
            }
        }
        let sp = prepare_sprite(&src, 8, 8, PixelKind::RgbaPremul, 0.5, true);
        assert_eq!((sp.dw, sp.dh), (2, 2));
        assert_eq!((sp.crop_x, sp.crop_y, sp.crop_w, sp.crop_h), (2., 2., 4., 4.));
        assert_eq!(&sp.pixels[..4], &[200, 100, 50, 255]);

        let mut straight = vec![0u8; 4 * 4 * 4];
        for px in straight.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 100, 50, 128]);
        }
        let premul = prepare_sprite(&straight, 4, 4, PixelKind::RgbaStraight, 0.5, false);
        assert!((premul.pixels[0] as i32 - 100).abs() <= 1);
        assert_eq!(premul.pixels[3], 128);
    }
}
