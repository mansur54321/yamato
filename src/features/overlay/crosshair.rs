//! The crosshair widget, drawn from a Valorant crosshair code as quickshell ii
//! draws it (`[crosshair] code` in config.toml).

use std::f64::consts::FRAC_PI_2;

use gtk::{cairo, prelude::*};

/// Valorant's own default, applied under the user's code.
const BASE_CODE: &str =
    "c;0;u;FFFFFF;h;1;o;0.5;t;1;d;0;a;1;z;2;0a;0.8;0l;6;0v;6;0g;0;0t;2;0o;3;1b;1;1a;0.35;1l;2;1v;2;1g;0;1t;2;1o;10";
/// quickshell ii's default code: a dot and four 10 px lines.
pub const DEFAULT_CODE: &str = "0;P;d;1;0l;10;0o;2;1b;0";

/// Valorant's colour presets by `c` index; 8 takes the `u` hex code.
const COLORS: [&str; 8] = ["FFFFFF", "00FF00", "7FFF00", "DFFF00", "FFFF00", "00FFFF", "FF00FF", "FF0000"];

#[derive(Clone, Debug, PartialEq)]
pub struct Lines {
    pub show: bool,
    pub opacity: f64,
    pub length: f64,
    pub vertical_length: f64,
    pub unbind_axes: bool,
    pub thickness: f64,
    pub offset: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Crosshair {
    pub color: (f64, f64, f64),
    pub outline: bool,
    pub outline_opacity: f64,
    pub outline_thickness: f64,
    pub dot: bool,
    pub dot_opacity: f64,
    pub dot_size: f64,
    pub inner: Lines,
    pub outer: Lines,
}

fn hex_color(hex: &str) -> Option<(f64, f64, f64)> {
    let hex = hex.get(..6)?;
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(|b| b as f64 / 255.0);
    Some((byte(0)?, byte(2)?, byte(4)?))
}

impl Crosshair {
    pub fn parse(code: &str) -> Self {
        let lines = || Lines {
            show: true,
            opacity: 1.0,
            length: 0.0,
            vertical_length: 0.0,
            unbind_axes: false,
            thickness: 0.0,
            offset: 0.0,
        };
        let mut c = Crosshair {
            color: (1.0, 1.0, 1.0),
            outline: false,
            outline_opacity: 0.0,
            outline_thickness: 0.0,
            dot: false,
            dot_opacity: 1.0,
            dot_size: 0.0,
            inner: lines(),
            outer: lines(),
        };
        let (mut color, mut color_code) = (0usize, "FFFFFF".to_owned());
        for code in [BASE_CODE, code] {
            let tokens: Vec<&str> = code.split(';').map(str::trim).collect();
            let mut i = 0;
            while i < tokens.len() {
                let key = tokens[i];
                // The ADS and sniper profiles follow the primary one.
                if key == "A" || key == "S" {
                    break;
                }
                let Some(value) = tokens.get(i + 1) else { break };
                let num = value.parse::<f64>().ok();
                let flag = num.map(|n| n != 0.0);
                let applied = match key {
                    "c" => num.map(|n| color = n as usize).is_some(),
                    "u" => {
                        color_code = value.to_string();
                        true
                    }
                    "h" => flag.map(|f| c.outline = f).is_some(),
                    "o" => num.map(|n| c.outline_opacity = n).is_some(),
                    "t" => num.map(|n| c.outline_thickness = n).is_some(),
                    "d" => flag.map(|f| c.dot = f).is_some(),
                    "a" => num.map(|n| c.dot_opacity = n).is_some(),
                    "z" => num.map(|n| c.dot_size = n).is_some(),
                    _ => {
                        let lines = match key.as_bytes().first() {
                            Some(b'0') => Some(&mut c.inner),
                            Some(b'1') => Some(&mut c.outer),
                            _ => None,
                        };
                        match (lines, &key.get(1..)) {
                            (Some(l), Some("b")) => flag.map(|f| l.show = f).is_some(),
                            (Some(l), Some("a")) => num.map(|n| l.opacity = n).is_some(),
                            (Some(l), Some("l")) => num.map(|n| l.length = n).is_some(),
                            (Some(l), Some("v")) => num.map(|n| l.vertical_length = n).is_some(),
                            (Some(l), Some("g")) => flag.map(|f| l.unbind_axes = f).is_some(),
                            (Some(l), Some("t")) => num.map(|n| l.thickness = n).is_some(),
                            (Some(l), Some("o")) => num.map(|n| l.offset = n).is_some(),
                            _ => false,
                        }
                    }
                };
                // "0;P;…": the version and the profile letter stand alone.
                i += if applied { 2 } else { 1 };
            }
        }
        c.color = match color {
            8 => hex_color(&color_code),
            n => COLORS.get(n).and_then(|h| hex_color(h)),
        }
        .unwrap_or((1.0, 1.0, 1.0));
        for l in [&mut c.inner, &mut c.outer] {
            if !l.unbind_axes {
                l.vertical_length = l.length;
            }
        }
        c
    }

    fn border(&self) -> f64 {
        if self.outline { self.outline_thickness } else { 0.0 }
    }

    /// Distance from the centre to where a set of lines starts.
    fn start(&self, lines: &Lines) -> f64 {
        (self.dot_size / 2.0).floor() + 1.0 + lines.offset
    }

    /// The side of the square it is drawn in.
    pub fn size(&self) -> i32 {
        let b = self.border();
        let mut size = self.dot_size + 2.0 * b;
        for l in [&self.inner, &self.outer] {
            if l.show {
                size = size.max((self.start(l) + l.length.max(l.vertical_length) + b) * 2.0);
            }
        }
        size.ceil() as i32 + 2
    }

    /// A rectangle with the outline drawn inside its edge.
    fn rect(&self, cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
        let b = self.border();
        if b > 0.0 {
            cr.set_source_rgba(0.0, 0.0, 0.0, self.outline_opacity);
            cr.rectangle(x, y, w, h);
            let _ = cr.fill();
        }
        let (r, g, bl) = self.color;
        cr.set_source_rgb(r, g, bl);
        cr.rectangle(x + b, y + b, (w - 2.0 * b).max(0.0), (h - 2.0 * b).max(0.0));
        let _ = cr.fill();
    }

    pub fn draw(&self, cr: &cairo::Context, width: f64, height: f64) {
        cr.set_antialias(cairo::Antialias::None);
        let (cx, cy) = ((width / 2.0).floor(), (height / 2.0).floor());
        let b = self.border();
        for l in [&self.inner, &self.outer] {
            if !l.show || l.thickness <= 0.0 {
                continue;
            }
            cr.push_group();
            let h = l.thickness + 2.0 * b;
            for index in 0..4 {
                let len = if index % 2 == 0 { l.length } else { l.vertical_length };
                if len <= 0.0 {
                    continue;
                }
                let correction = if l.thickness as i64 % 2 == 1 && index > 1 { 1.0 } else { 0.0 };
                cr.save().ok();
                cr.translate(cx, cy);
                cr.rotate(index as f64 * FRAC_PI_2);
                self.rect(cr, self.start(l) - b + correction, -(h / 2.0), len + 2.0 * b, h);
                cr.restore().ok();
            }
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(l.opacity);
        }
        if self.dot && self.dot_size > 0.0 {
            cr.push_group();
            let s = self.dot_size + 2.0 * b;
            self.rect(cr, cx - (s / 2.0).floor(), cy - (s / 2.0).floor(), s, s);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(self.dot_opacity);
        }
    }
}

/// `[crosshair]` in config.toml.
#[derive(serde::Deserialize)]
#[serde(default)]
struct Config {
    code: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { code: DEFAULT_CODE.into() }
    }
}

/// `[crosshair] code` as configured now.
pub fn code() -> String {
    crate::config::section::<Config>("crosshair").code
}

pub fn build() -> gtk::Widget {
    let crosshair = Crosshair::parse(&code());
    let side = crosshair.size();
    let area = gtk::DrawingArea::builder()
        .content_width(side)
        .content_height(side)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .can_target(false)
        .css_classes(["overlay-crosshair"])
        .build();
    area.set_draw_func(move |_, cr, w, h| crosshair.draw(cr, w as f64, h as f64));
    area.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_code_overrides_the_base() {
        let c = Crosshair::parse(DEFAULT_CODE);
        assert!(c.dot && c.outline && !c.outer.show);
        assert_eq!((c.inner.length, c.inner.vertical_length, c.inner.offset), (10.0, 10.0, 2.0));
        assert_eq!((c.inner.thickness, c.inner.opacity, c.dot_size), (2.0, 0.8, 2.0));
        assert_eq!(c.color, (1.0, 1.0, 1.0));
    }

    #[test]
    fn colours_and_unbound_axes() {
        let c = Crosshair::parse("0;P;c;7;0g;1;0l;4;0v;9");
        assert_eq!(c.color, (1.0, 0.0, 0.0));
        assert_eq!((c.inner.length, c.inner.vertical_length), (4.0, 9.0));
        let c = Crosshair::parse("0;P;c;8;u;00FF00FF;A;c;1");
        assert_eq!(c.color, (0.0, 1.0, 0.0));
    }

    #[test]
    fn size_holds_the_lines() {
        // Inner lines: start 1 + 1 + 2 = 4, length 10, outline 1 → (4 + 10 + 1) · 2 + 2.
        assert_eq!(Crosshair::parse(DEFAULT_CODE).size(), 32);
    }
}
