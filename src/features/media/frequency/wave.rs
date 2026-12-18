//! Travelling reflections follow the painted locks in the print's own
//! 4090 × 2182 coordinates. Each point receives the pose used for that
//! lock on the current frame. The hair itself is the alpha mask.

use gtk::{graphene::Point, gsk, prelude::*};

use super::motion::Pulse;
use super::paint::{At, glow};
use super::wind::displaced;

pub(super) const CROWN: &[At] = &[
    (2650., 1432.),
    (2436., 1304.),
    (2232., 1164.),
    (2038., 1041.),
    (1844., 950.),
    (1625., 878.),
    (1436., 853.),
    (1240., 838.),
    (1061., 816.),
    (901., 854.),
    (761., 957.),
    (677., 1082.),
    (629., 1167.),
];
pub(super) const CREST: &[At] = &[
    (2660., 1596.),
    (2400., 1510.),
    (2150., 1388.),
    (1925., 1250.),
    (1674., 1164.),
    (1413., 1129.),
    (1150., 1154.),
    (930., 1242.),
    (730., 1331.),
    (544., 1466.),
    (409., 1622.),
    (351., 1799.),
    (371., 1996.),
];
pub(super) const CURL: &[At] = &[
    (2644., 1791.),
    (2470., 1733.),
    (2292., 1694.),
    (2090., 1633.),
    (1898., 1595.),
    (1674., 1586.),
    (1442., 1587.),
    (1234., 1609.),
    (1035., 1693.),
    (893., 1807.),
    (825., 1885.),
];

pub(super) fn along(points: &[At], fraction: f32, wind: f32) -> At {
    let pos = fraction.clamp(0., 1.) * (points.len() - 1) as f32;
    let i = (pos as usize).min(points.len() - 2);
    let t = pos - i as f32;
    let a = points[i.saturating_sub(1)];
    let b = points[i];
    let c = points[i + 1];
    let d = points[(i + 2).min(points.len() - 1)];
    let cubic = |a: f32, b: f32, c: f32, d: f32| {
        b + 0.5 * t * (c - a + t * (2. * a - 5. * b + 4. * c - d + t * (3. * (b - c) + d - a)))
    };
    displaced(cubic(a.0, b.0, c.0, d.0), cubic(a.1, b.1, c.1, d.1), wind)
}

fn reflection(s: &gtk::Snapshot, at: At, angle: f32, size: At, color: u32, k: f32) {
    s.save();
    s.translate(&Point::new(at.0, at.1));
    s.rotate(angle);
    glow(s, (0., 0.), size, color, k);
    s.restore();
}

pub(super) fn draw(s: &gtk::Snapshot, hair: &gsk::RenderNode, time: f32, pulse: Pulse) {
    let power = pulse.intensity();
    if power < 0.008 {
        return;
    }
    // All three reflections share the same moving silhouette. Composite
    // the light first so the renderer only has to mask the locks once.
    let light = gtk::Snapshot::new();
    for (path, delay, span, color, r) in
        [(CROWN, 0.08, 1.27, 0x7df1f2, 55.), (CREST, 0.17, 1.51, 0x71efd9, 124.), (CURL, 0.34, 1.43, 0xffef99, 53.)]
    {
        let u = (pulse.age - delay) / span;
        if u <= 0. || u >= 1.09 {
            continue;
        }
        let k = 0.50 * power * (u * 6.).min(1.) * ((1.09 - u) * 6.).min(1.);
        let p = along(path, u, time);
        let prev = along(path, u.min(1.) - 0.02, time);
        let angle = (prev.1 - p.1).atan2(prev.0 - p.0).to_degrees();
        reflection(&light, p, angle, (278., r * 1.55), color, k * 0.58);
        reflection(&light, p, angle + 63., (r * 1.74, 39.), 0xfbfff8, k * 0.94);
        reflection(&light, p, angle + 63., (r * 1.18, 10.), 0xffffff, k);
        let tail = along(path, u - 0.044, time);
        reflection(&light, tail, angle + 58., (r, 15.), 0xb2fff6, k * 0.63);
    }
    if let Some(light) = light.to_node() {
        s.push_clip(&light.bounds());
        s.push_mask(gsk::MaskMode::Alpha);
        s.append_node(hair);
        s.pop();
        s.append_node(&light);
        s.pop();
        s.pop();
    }
}

#[test]
fn highlights_follow_the_joints_without_switching_locks_in_a_gust() {
    for path in [CROWN, CREST, CURL] {
        for i in 0..50 {
            let t = i as f32 * 0.37;
            let mut old = along(path, 0., t);
            for j in 1..=1000 {
                let p = along(path, j as f32 / 1000., t);
                assert!((p.0 - old.0).hypot(p.1 - old.1) < 5., "jump at {j} / 1000 on {:?}: {old:?} -> {p:?}", path[0]);
                old = p;
            }
        }
    }
}
