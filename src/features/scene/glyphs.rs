//! Characters on a grid, drawn as text nodes built by hand: one glyph string per
//! colour with every glyph placed by its offsets, so a screen of forty thousand
//! characters costs no shaping. Also the way a picture becomes such characters.

use std::collections::HashMap;
use std::sync::OnceLock;

use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};

use super::apple::RAMP;

const FAMILY: &str = "JetBrainsMono Nerd Font,JetBrains Mono,IBM Plex Mono,monospace";
/// Samples of a picture across and down one character cell.
pub const SAMPLES: (usize, usize) = (3, 6);

/// A fixed-width font and the glyphs of its printable ASCII.
pub struct Mono {
    font: pango::Font,
    glyphs: [u32; 128],
    /// A shaped glyph to copy: a glyph string made by hand has no flags of its
    /// own, and the GPU renderers draw a glyph flagged as coloured in white.
    shaped: pango::GlyphInfo,
    /// A cell's size, px.
    pub cw: f32,
    pub ch: f32,
    /// From a cell's top to the baseline.
    base: f32,
}

impl Mono {
    /// Characters `px` tall; None when no font answers.
    pub fn new(context: &pango::Context, px: f32) -> Option<Mono> {
        let mut desc = pango::FontDescription::from_string(FAMILY);
        desc.set_weight(pango::Weight::Bold);
        desc.set_absolute_size(f64::from(px) * f64::from(pango::SCALE));
        let layout = pango::Layout::new(context);
        layout.set_font_description(Some(&desc));
        let mut glyphs = [0u32; 128];
        let mut found = None;
        // One character at a time: a run of several could come back as a ligature.
        for c in 33u8..127 {
            layout.set_text(std::str::from_utf8(&[c]).ok()?);
            let line = layout.line_readonly(0)?;
            let runs = line.runs();
            let run = runs.first()?;
            let string = run.glyph_string();
            let info = string.glyph_info().first()?;
            glyphs[c as usize] = info.glyph();
            if found.is_none() {
                found = Some((run.item().analysis().font(), info.geometry().width(), *info));
            }
        }
        let (font, advance, shaped) = found?;
        let metrics = font.metrics(None);
        let scale = pango::SCALE as f32;
        let (ascent, descent) = (metrics.ascent() as f32 / scale, metrics.descent() as f32 / scale);
        let cw = advance as f32 / scale;
        // Rows a little closer than the font asks: twice the width, so a cell is
        // two squares and pictures keep their shape.
        let ch = (cw * 2.0).round().max(1.0);
        Some(Mono { font, glyphs, shaped, cw, ch, base: ((ch - ascent - descent) / 2.0 + ascent).round() })
    }
}

/// A glyph and where it goes: x and y in Pango units, the glyph's id.
type Placed = (i32, i32, u32);

/// Characters to draw, gathered by colour.
#[derive(Default)]
pub struct Batch {
    index: HashMap<u32, usize>,
    runs: Vec<(u32, Vec<Placed>)>,
    last: Option<(u32, usize)>,
}

pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    q(r) << 24 | q(g) << 16 | q(b) << 8 | q(a)
}

pub fn color(key: u32) -> gdk::RGBA {
    let c = |shift: u32| (key >> shift & 0xff) as f32 / 255.0;
    gdk::RGBA::new(c(24), c(16), c(8), c(0))
}

impl Batch {
    /// The character `c` in cell (`col`, `row`), coloured `key` (see `rgba`).
    pub fn put(&mut self, mono: &Mono, col: i32, row: i32, c: u8, key: u32) {
        let run = match self.last {
            Some((k, run)) if k == key => run,
            _ => {
                let run = *self.index.entry(key).or_insert_with(|| {
                    self.runs.push((key, Vec::new()));
                    self.runs.len() - 1
                });
                self.last = Some((key, run));
                run
            }
        };
        let scale = pango::SCALE as f32;
        self.runs[run].1.push((
            (col as f32 * mono.cw * scale) as i32,
            ((row as f32 * mono.ch + mono.base) * scale) as i32,
            mono.glyphs[(c & 127) as usize],
        ));
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// One text node per colour, the grid's corner at the origin.
    pub fn nodes(&self, mono: &Mono) -> Vec<gsk::RenderNode> {
        let origin = graphene::Point::new(0.0, 0.0);
        self.runs
            .iter()
            .filter_map(|(key, cells)| {
                let mut string = pango::GlyphString::new();
                string.set_size(cells.len() as i32);
                for (info, (x, y, glyph)) in string.glyph_info_mut().iter_mut().zip(cells) {
                    *info = mono.shaped;
                    info.set_glyph(*glyph);
                    let geometry = info.geometry_mut();
                    geometry.set_width(0);
                    geometry.set_x_offset(*x);
                    geometry.set_y_offset(*y);
                }
                gsk::TextNode::new(&mono.font, &string, &color(*key), &origin).map(|n| n.upcast())
            })
            .collect()
    }

    pub fn draw(&self, mono: &Mono, snapshot: &gtk::Snapshot) {
        for node in self.nodes(mono) {
            snapshot.append_node(node);
        }
    }
}

/// Quarters of a pixel a glyph may stand off the pixel grid, across and down.
const PHASES: usize = 4;

/// A glyph's ink as the renderer draws it, cut to its box: `x`, `y` from the
/// whole pixel its origin falls in.
struct Ink {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    alpha: Vec<u8>,
}

/// The characters of `RAMP` as the renderer itself draws them, white on
/// nothing, at every quarter pixel across and down: a screen of characters is
/// then put together as one mask on the CPU, not drawn glyph by glyph for every
/// frame. Made for one cell size and one scale.
pub struct Atlas {
    scale: f32,
    cell: (f32, f32),
    inks: Vec<Ink>,
}

impl Atlas {
    pub fn new(mono: &Mono, renderer: &gsk::Renderer, scale: f32) -> Option<Atlas> {
        let (cw, ch) = (mono.cw * scale, mono.ch * scale);
        // Room for any glyph's ink around its origin.
        let (sw, sh) = ((cw * 3.0).ceil() as usize + 4, (ch * 3.0).ceil() as usize + 4);
        let (ox, oy) = (cw.ceil() as usize + 2, (ch * 2.0).ceil() as usize + 2);
        let count = RAMP.len() * PHASES * PHASES;
        let across = 16;
        let (tw, th) = (across * sw, count.div_ceil(across) * sh);
        let units = pango::SCALE as f32 / scale;
        let mut placed = Vec::with_capacity(count);
        let mut origins = Vec::with_capacity(count);
        for i in 0..count {
            let (c, fy, fx) = (RAMP[i / (PHASES * PHASES)], i / PHASES % PHASES, i % PHASES);
            let (x, y) = ((i % across * sw + ox) as f32, (i / across * sh + oy) as f32);
            let (gx, gy) = (x + fx as f32 / PHASES as f32, y + fy as f32 / PHASES as f32);
            origins.push((x as usize, y as usize));
            if c != b' ' {
                placed.push(((gx * units).round() as i32, (gy * units).round() as i32, mono.glyphs[c as usize]));
            }
        }
        // All in white: the ink is the alpha.
        let batch = Batch { runs: vec![(u32::MAX, placed)], ..Batch::default() };
        let snapshot = gtk::Snapshot::new();
        snapshot.scale(scale, scale);
        batch.draw(mono, &snapshot);
        let node = snapshot.to_node()?;
        let texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, tw as f32, th as f32)));
        let mut pixels = vec![0u8; tw * th * 4];
        texture.download(&mut pixels, tw * 4);
        let inks = origins
            .iter()
            .enumerate()
            .map(|(i, &(x0, y0))| {
                let (left, top) = (i % across * sw, i / across * sh);
                let at = |x: usize, y: usize| pixels[((top + y) * tw + left + x) * 4 + 3];
                let rows: Vec<usize> = (0..sh).filter(|&y| (0..sw).any(|x| at(x, y) != 0)).collect();
                let cols: Vec<usize> = (0..sw).filter(|&x| (0..sh).any(|y| at(x, y) != 0)).collect();
                let (Some(&y1), Some(&y2), Some(&x1), Some(&x2)) = (rows.first(), rows.last(), cols.first(), cols.last())
                else {
                    return Ink { x: 0, y: 0, w: 0, h: 0, alpha: Vec::new() };
                };
                let (w, h) = (x2 - x1 + 1, y2 - y1 + 1);
                let alpha = (y1..=y2).flat_map(|y| (x1..=x2).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect();
                Ink { x: (left + x1) as i32 - x0 as i32, y: (top + y1) as i32 - y0 as i32, w, h, alpha }
            })
            .collect();
        Some(Atlas { scale, cell: (mono.cw, mono.ch), inks })
    }

    pub fn fits(&self, mono: &Mono, scale: f32) -> bool {
        self.scale == scale && self.cell == (mono.cw, mono.ch)
    }

    /// `picture` in characters as one node: its colours, a pixel a cell, seen
    /// through the characters' ink. `size` is the screen's, in pixels.
    pub fn node(&self, mono: &Mono, picture: &Picture, size: (usize, usize)) -> gsk::RenderNode {
        let (w, h) = size;
        // Fresh zeroed memory costs nothing until written; it goes to the texture as it is.
        let mut mask = vec![0u8; w * h];
        let mut colours = vec![0u8; picture.cols * picture.rows * 3];
        let (q, scale) = (PHASES as f32, self.scale);
        let units = pango::SCALE as f32;
        for (i, &(level, key)) in picture.cells.iter().enumerate() {
            if level == 0 {
                continue;
            }
            colours[i * 3..i * 3 + 3].copy_from_slice(&key.to_be_bytes()[..3]);
            let (col, row) = (i % picture.cols, i / picture.cols);
            // Where `Batch::put` puts it, in Pango units, then on the screen.
            let x = (col as f32 * mono.cw * units) as i32 as f32 / units * scale;
            let y = ((row as f32 * mono.ch + mono.base) * units) as i32 as f32 / units * scale;
            let (x, y) = ((x * q).round() as i32, (y * q).round() as i32);
            let (fx, fy) = (x.rem_euclid(PHASES as i32) as usize, y.rem_euclid(PHASES as i32) as usize);
            let ink = &self.inks[(level as usize * PHASES + fy) * PHASES + fx];
            let (left, top) = (x.div_euclid(PHASES as i32) + ink.x, y.div_euclid(PHASES as i32) + ink.y);
            for r in 0..ink.h {
                let yy = top + r as i32;
                if yy < 0 || yy >= h as i32 {
                    continue;
                }
                let (from, to) = (left.max(0), (left + ink.w as i32).min(w as i32));
                if from >= to {
                    continue;
                }
                let src = &ink.alpha[r * ink.w + (from - left) as usize..r * ink.w + (to - left) as usize];
                let dst = &mut mask[yy as usize * w + from as usize..yy as usize * w + to as usize];
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = (*d).max(*s);
                }
            }
        }
        let ink = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::A8, &glib::Bytes::from_owned(mask), w);
        let colours = gdk::MemoryTexture::new(
            picture.cols as i32,
            picture.rows as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(colours),
            picture.cols * 3,
        );
        let grid = graphene::Rect::new(0.0, 0.0, picture.cols as f32 * mono.cw, picture.rows as f32 * mono.ch);
        let source = gsk::TextureScaleNode::new(&colours, &grid, gsk::ScalingFilter::Nearest);
        let screen = graphene::Rect::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);
        let mask = gsk::TextureNode::new(&ink, &screen);
        gsk::MaskNode::new(source, mask, gsk::MaskMode::Alpha).upcast()
    }
}

/// A picture in characters, row by row: the index into `RAMP` (0 is nothing) and
/// the colour of every cell.
pub struct Picture {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<(u8, u32)>,
}

/// Turns pixels into characters. `pixels` holds `cols * SAMPLES.0` by
/// `rows * SAMPLES.1` pixels of `bpp` bytes in rows of `stride`, red first, or
/// blue first when `bgr`. `bits` of each colour channel are kept: fewer colours
/// are fewer text nodes.
pub fn picture(pixels: &[u8], stride: usize, bpp: usize, bgr: bool, cols: usize, rows: usize, bits: u32) -> Picture {
    let (sx, sy) = SAMPLES;
    let mut cells = Vec::with_capacity(cols * rows);
    let levels = ((1u32 << bits) - 1) as f32;
    let (ri, bi) = if bgr { (2, 0) } else { (0, 2) };
    // Powers by cached LUT: eliminates 9,182 powf() calls and 2 Vec allocs per frame.
    let steps = sx * sy * 255;
    static TABLES: OnceLock<(Vec<u8>, Vec<f32>)> = OnceLock::new();
    let (level_of, lift_of) = TABLES.get_or_init(|| {
        let n = (sx * sy) as f32 * 255.0;
        let top = (RAMP.len() - 1) as f32;
        let mut level_of = Vec::with_capacity(steps + 1);
        let mut lift_of = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let v = i as f32 / n;
            level_of.push((v.powf(0.75) * top).round() as u8);
            // The character carries the brightness, so the colour is lifted: dark
            // parts stay dim but keep their hue.
            lift_of.push(if i == 0 { 0.0 } else { v.powf(0.42) / v / n });
        }
        (level_of, lift_of)
    });
    for row in 0..rows {
        for col in 0..cols {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for y in 0..sy {
                let at = (row * sy + y) * stride + col * sx * bpp;
                let Some(line) = pixels.get(at..at + sx * bpp) else { continue };
                for px in line.chunks_exact(bpp) {
                    r += u32::from(px[ri]);
                    g += u32::from(px[1]);
                    b += u32::from(px[bi]);
                }
            }
            let light = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
            let level = level_of[(light.round() as usize).min(steps)];
            let peak = r.max(g).max(b);
            if level == 0 || peak == 0 {
                cells.push((0, 0));
                continue;
            }
            let lift = lift_of[peak as usize];
            let q = |v: u32| ((v as f32 * lift).min(1.0) * levels).round() / levels;
            cells.push((level, rgba(q(r), q(g), q(b), 1.0)));
        }
    }
    Picture { cols, rows, cells }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_light_and_hue() {
        let (cols, rows) = (2, 1);
        let (sx, sy) = SAMPLES;
        let stride = cols * sx * 3;
        let mut pixels = vec![0u8; stride * rows * sy];
        // The left cell stays black, the right one is pure red.
        for y in 0..sy {
            for x in sx..2 * sx {
                pixels[y * stride + x * 3] = 255;
            }
        }
        let p = picture(&pixels, stride, 3, false, cols, rows, 4);
        assert_eq!(p.cells[0], (0, 0));
        let (level, key) = p.cells[1];
        assert!(level > 3 && (level as usize) < RAMP.len());
        assert_eq!(key, rgba(1.0, 0.0, 0.0, 1.0));
        // Blue first: the same bytes are a blue cell.
        let p = picture(&pixels, stride, 3, true, cols, rows, 4);
        assert_eq!(p.cells[1].1, rgba(0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn keys_round_trip() {
        let c = color(rgba(1.0, 0.5, 0.0, 1.0));
        assert!((c.red() - 1.0).abs() < 0.01 && (c.green() - 0.5).abs() < 0.01 && c.blue() == 0.0 && c.alpha() == 1.0);
    }
}
