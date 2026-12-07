//! Characters on a grid, drawn as text nodes built by hand: one glyph string per
//! colour with every glyph placed by its offsets, so a screen of forty thousand
//! characters costs no shaping. Also the way a picture becomes such characters.

use std::collections::HashMap;

use gtk::{gdk, graphene, gsk, pango, prelude::*};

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
    let n = (sx * sy) as f32 * 255.0;
    let top = (RAMP.len() - 1) as f32;
    let levels = ((1u32 << bits) - 1) as f32;
    let (ri, bi) = if bgr { (2, 0) } else { (0, 2) };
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
            let (r, g, b) = (r as f32 / n, g as f32 / n, b as f32 / n);
            let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let level = (light.powf(0.75) * top).round() as u8;
            let peak = r.max(g).max(b);
            if level == 0 || peak <= 0.0 {
                cells.push((0, 0));
                continue;
            }
            // The character carries the brightness, so the colour is lifted:
            // dark parts stay dim but keep their hue.
            let lift = peak.powf(0.42) / peak;
            let q = |v: f32| ((v * lift).min(1.0) * levels).round() / levels;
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
