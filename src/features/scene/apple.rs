//! The apple in the middle of the scene, a solid drawn in characters. A cardioid
//! turned about its axis is the body (its cusp is the hollow the stem sits in),
//! five soft lobes and a small basin shape the underside, a bent stem and a
//! folded leaf top it; a sphere can take a bite out of its side. The surface is
//! sampled once into points; every frame they are turned, thrown at a small depth
//! buffer (two samples wide and two tall in each character cell) and lit from the
//! upper left with a rim of back light. A cell becomes a character by its
//! brightness and a shade of its material's colour.

use std::f32::consts::{PI, TAU};

/// Brightness to character, dark to bright.
pub const RAMP: &[u8] = b" .,:;!i+*oxaOX#%@";
/// Shades of a material's colour.
pub const SHADES: usize = 8;
/// Model units the grid spans: the body is 2.6 wide and 2.25 tall, the rest is
/// room for the stem, the leaf and the lean.
pub const SPAN: f32 = 3.7;

/// The body's middle below the hollow, which is the model's origin.
const MIDDLE: f32 = -0.875;
/// How far the apple leans off the axis it turns about, so the turn shows.
const TILT: f32 = -0.30;
const BITE: [f32; 3] = [1.42, -0.62, 0.0];
const BITE_RADIUS: f32 = 0.62;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Material {
    Skin,
    Flesh,
    Stem,
    Leaf,
}

#[derive(Clone, Copy)]
pub struct Cell {
    pub col: u16,
    pub row: u16,
    /// Index into `RAMP`, never 0.
    pub level: u8,
    /// 0 dark … `SHADES - 1` bright.
    pub shade: u8,
    pub material: Material,
}

struct Point {
    p: [f32; 3],
    n: [f32; 3],
    material: Material,
    /// Skin the bite removes.
    bitten: bool,
}

#[derive(Default)]
pub struct Apple {
    points: Vec<Point>,
    /// The cells across and down that `cells` were drawn into.
    pub grid: (usize, usize),
    depth: Vec<f32>,
    winner: Vec<u32>,
    pub cells: Vec<Cell>,
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let len = dot(a, a).sqrt().max(1e-6);
    [a[0] / len, a[1] / len, a[2] / len]
}

/// The body's distance from the hollow at polar angle `theta` (0 is up) and
/// turn `phi`.
fn radius(theta: f32, phi: f32) -> f32 {
    let d = (PI - theta) / 0.30;
    let basin = 1.0 - 0.07 * (-d * d).exp();
    let lobes = 0.05 * smoothstep(1.1, 2.7, theta) * (5.0 * phi).cos();
    (1.0 - theta.cos()) * basin * (1.0 + lobes)
}

fn body(theta: f32, phi: f32) -> [f32; 3] {
    let r = radius(theta, phi);
    [r * theta.sin() * phi.cos(), r * theta.cos(), r * theta.sin() * phi.sin()]
}

fn inside(q: [f32; 3]) -> bool {
    let r = dot(q, q).sqrt();
    r < 1e-4 || r < radius((q[1] / r).clamp(-1.0, 1.0).acos(), q[2].atan2(q[0]))
}

fn stem(s: f32) -> [f32; 3] {
    [0.22 * s * s, -0.02 + 0.70 * s, 0.06 * s * s]
}

/// Samples the whole apple, a point every `step` model units.
fn sample(step: f32) -> Vec<Point> {
    let mut points = Vec::new();
    let e = 1e-3;
    let rings = (4.0 / step).ceil() as usize;
    for i in 0..=rings {
        let theta = (i as f32 + 0.5) / (rings as f32 + 1.0) * PI;
        let around = ((TAU * radius(theta, 0.0) * theta.sin() / step).ceil() as usize).max(6);
        for j in 0..around {
            let phi = j as f32 / around as f32 * TAU;
            let p = body(theta, phi);
            let n = unit(cross(sub(body(theta, phi + e), p), sub(body(theta + e, phi), p)));
            let d = sub(p, BITE);
            points.push(Point { p, n, material: Material::Skin, bitten: dot(d, d) < BITE_RADIUS * BITE_RADIUS });
        }
    }
    // What the bite leaves: the part of its sphere inside the body.
    let rings = (PI * BITE_RADIUS / step).ceil() as usize;
    for i in 0..=rings {
        let a = i as f32 / rings as f32 * PI;
        let around = ((TAU * BITE_RADIUS * a.sin() / step).ceil() as usize).max(1);
        for j in 0..around {
            let b = j as f32 / around as f32 * TAU;
            let n = [-a.cos(), -a.sin() * b.cos(), -a.sin() * b.sin()];
            let p = add(BITE, n, -BITE_RADIUS);
            if inside(p) {
                points.push(Point { p, n, material: Material::Flesh, bitten: false });
            }
        }
    }
    let along = (0.8 / step).ceil() as usize;
    for i in 0..=along {
        let s = i as f32 / along as f32;
        let (c, thick) = (stem(s), 0.055 + 0.025 * s);
        let t = unit(sub(stem(s + e), c));
        let u = unit(cross(t, [0.0, 0.0, 1.0]));
        let v = cross(t, u);
        let around = ((TAU * thick / step).ceil() as usize).max(6);
        for j in 0..around {
            let psi = j as f32 / around as f32 * TAU;
            let n = add([0.0; 3], add([0.0; 3], u, psi.cos()), 1.0);
            let n = unit(add(n, v, psi.sin()));
            points.push(Point { p: add(c, n, thick), n, material: Material::Stem, bitten: false });
        }
    }
    // The leaf: an arched midrib out of the stem, a pointed blade folded along it.
    let (base, out) = (stem(0.55), unit([0.80, 0.42, 0.30]));
    let side = unit(cross(out, [0.0, 1.0, 0.0]));
    let up = cross(side, out);
    let (length, along) = (0.85, (0.85 / step).ceil() as usize);
    for i in 0..=along {
        let a = i as f32 / along as f32;
        let rib = add(add(base, out, length * a), up, 0.16 * (PI * a).sin() - 0.14 * a * a);
        let half = 0.24 * (PI * a.powf(0.75)).sin().max(0.0).powf(0.9);
        let across = (2.0 * half / step).ceil() as usize;
        for j in 0..=across {
            let b = if across == 0 { 0.0 } else { j as f32 / across as f32 * 2.0 - 1.0 };
            let p = add(add(rib, side, b * half), up, 0.35 * b.abs() * half);
            let n = unit(add(up, side, -0.35 * b.signum()));
            points.push(Point { p, n, material: Material::Leaf, bitten: false });
        }
    }
    points
}

impl Apple {
    /// Draws the apple into `cols` x `rows` cells that are `aspect` times as tall
    /// as wide: turned by `yaw` about the vertical, leaning by `lean` (sideways
    /// and towards the viewer, radians), with a bite when `bitten`.
    pub fn render(&mut self, cols: usize, rows: usize, aspect: f32, yaw: f32, lean: (f32, f32), bitten: bool) {
        self.cells.clear();
        if cols == 0 || rows == 0 {
            return;
        }
        if self.grid != (cols, rows) {
            self.grid = (cols, rows);
            // Six tenths of a sample apart, so none is missed head on.
            self.points = sample(SPAN / (2.0 * cols as f32) * 0.6);
        }
        let (w, h) = (cols * 2, rows * 2);
        self.depth.clear();
        self.depth.resize(w * h, f32::NEG_INFINITY);
        self.winner.clear();
        self.winner.resize(w * h, u32::MAX);

        // Precompute combined rotation matrix Rx(lean.1) * Ry(yaw + lean.0) * Rz(TILT).
        let ((st, ct), (sy, cy)) = (TILT.sin_cos(), (yaw + lean.0).sin_cos());
        let (sx, cx) = lean.1.sin_cos();
        let r0 = [ct * cy, -st * cy, sy];
        let r1 = [st * cx + ct * sy * sx, ct * cx - st * sy * sx, -cy * sx];
        let r2 = [st * sx - ct * sy * cx, ct * sx + st * sy * cx, cy * cx];
        let turn = |v: [f32; 3]| [dot(r0, v), dot(r1, v), dot(r2, v)];

        let kx = 2.0 * cols as f32 / SPAN;
        let ky = kx / aspect;
        let key = unit([-0.50, 0.62, 0.60]);
        let half = unit([key[0], key[1], key[2] + 1.0]);
        for (idx, point) in self.points.iter().enumerate() {
            if point.bitten && bitten || point.material == Material::Flesh && !bitten {
                continue;
            }
            if point.material != Material::Leaf && dot(r2, point.n) <= 0.0 {
                continue;
            }
            let p = turn([point.p[0], point.p[1] - MIDDLE, point.p[2]]);
            let (x, y) = ((p[0] * kx + cols as f32) as isize, (rows as f32 - p[1] * ky) as isize);
            if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                continue;
            }
            let at = y as usize * w + x as usize;
            if p[2] <= self.depth[at] {
                continue;
            }
            self.depth[at] = p[2];
            self.winner[at] = idx as u32;
        }
        let top = (RAMP.len() - 1) as f32;
        for row in 0..rows {
            for col in 0..cols {
                let (mut sum, mut hit, mut votes) = (0.0, 0, [0u8; 5]);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let at = (row * 2 + dy) * w + col * 2 + dx;
                    let idx = self.winner[at];
                    if idx == u32::MAX {
                        continue;
                    }
                    let point = &self.points[idx as usize];
                    let mut n = turn(point.n);
                    if n[2] <= 0.0 {
                        n = [-n[0], -n[1], -n[2]];
                    }
                    let diffuse = dot(n, key).max(0.0);
                    let gloss = dot(n, half).max(0.0).powi(110);
                    // Back light on the edge away from the key light.
                    let rim = (1.0 - n[2]).powi(3) * (0.45 + 0.55 * n[0].max(0.0));
                    let light = match point.material {
                        Material::Skin => 0.15 + 0.56 * diffuse + 0.95 * gloss + 0.55 * rim,
                        Material::Flesh => 0.30 + 0.60 * diffuse + 0.2 * rim,
                        Material::Stem => 0.25 + 0.55 * diffuse,
                        Material::Leaf => 0.22 + 0.55 * diffuse + 0.25 * gloss,
                    }
                    .min(1.0);
                    sum += light;
                    hit += 1;
                    votes[point.material as usize + 1] += 1;
                }
                if hit == 0 {
                    continue;
                }
                let kind = (1..5).max_by_key(|k| votes[*k]).unwrap_or(1);
                let material = [Material::Skin, Material::Flesh, Material::Stem, Material::Leaf][kind - 1];
                // The character thins out at the edge; the shade does not.
                let level = ((sum / 4.0).powf(0.8) * top).round().clamp(1.0, top) as u8;
                let shade = ((sum / hit as f32) * SHADES as f32).min(SHADES as f32 - 1.0) as u8;
                self.cells.push(Cell { col: col as u16, row: row as u16, level, shade, material });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(apple: &Apple, cols: usize, rows: usize) -> String {
        let mut grid = vec![vec![' '; cols]; rows];
        for c in &apple.cells {
            grid[c.row as usize][c.col as usize] = RAMP[c.level as usize] as char;
        }
        grid.into_iter().map(|r| r.into_iter().collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn fills_its_grid_without_holes() {
        let mut apple = Apple::default();
        apple.render(64, 32, 2.0, 0.7, (0.0, 0.0), false);
        let text = picture(&apple, 64, 32);
        println!("{text}");
        // The body covers the middle of the grid solidly.
        for row in 12..22 {
            let line: Vec<char> = text.lines().nth(row).unwrap().chars().collect();
            assert!(line[24..40].iter().all(|c| *c != ' '), "hole in row {row}: {:?}", line);
        }
        assert!(apple.cells.iter().any(|c| c.material == Material::Stem));
        assert!(apple.cells.iter().any(|c| c.material == Material::Leaf));
        assert!(apple.cells.iter().all(|c| c.material != Material::Flesh));
        // Nothing reaches the grid's edge: the apple fits with its lean.
        assert!(apple.cells.iter().all(|c| c.col > 0 && c.col < 63 && c.row > 0 && c.row < 31));
    }

    #[test]
    fn a_bite_shows_flesh() {
        let mut apple = Apple::default();
        apple.render(64, 32, 2.0, -1.3, (0.0, 0.0), true);
        println!("{}", picture(&apple, 64, 32));
        assert!(apple.cells.iter().any(|c| c.material == Material::Flesh));
    }
}
