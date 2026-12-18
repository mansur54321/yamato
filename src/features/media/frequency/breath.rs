//! The shoulder rises as a single plate. Short bands at the neckline
//! and the upper arm take up the motion, with the collar and cuff pinned.

use super::wind::line;
use gtk::{gdk, glib, graphene::Rect, prelude::*};

pub(super) const X: usize = 2816;
pub(super) const W: usize = 648;
pub(super) const JOINTS: [usize; 4] = [1286, 1354, 1616, 1732];

// Silhouette in the source illustration. The right boundary runs under
// the foreground hair. Fade there so the strand always stays in front.
const LEFT: &[(usize, usize)] = &[
    (1286, 3086),
    (1290, 3083),
    (1297, 3069),
    (1309, 3043),
    (1321, 3009),
    (1328, 2985),
    (1333, 2982),
    (1345, 2973),
    (1357, 2968),
    (1385, 2958),
    (1386, 2941),
    (1392, 2923),
    (1396, 2912),
    (1412, 2905),
    (1420, 2901),
    (1436, 2895),
    (1448, 2881),
    (1464, 2866),
    (1480, 2853),
    (1492, 2843),
    (1498, 2839),
    (1520, 2835),
    (1567, 2829),
    (1621, 2829),
    (1645, 2830),
    (1692, 2824),
    (1732, 2822),
];
const RIGHT: &[(usize, usize)] = &[
    (1286, 3338),
    (1297, 3343),
    (1309, 3354),
    (1321, 3371),
    (1345, 3403),
    (1369, 3430),
    (1381, 3442),
    (1393, 3451),
    (1405, 3457),
    (1417, 3460),
    (1453, 3440),
    (1501, 3407),
    (1537, 3377),
    (1573, 3343),
    (1609, 3302),
    (1645, 3256),
    (1669, 3221),
    (1693, 3176),
    (1717, 3133),
    (1732, 3101),
];

pub(super) struct Breath<T>(pub(super) [T; 3]);

pub(super) fn lift(t: f32) -> f32 {
    let phase = 1.31 * t + 0.20 * (0.64 * t).sin();
    let cycle = 0.5 - 0.5 * (phase + 0.16 * (phase - 0.9).sin()).cos();
    (6.2 + 0.7 * (0.85 * t).cos()) * cycle
}

impl Breath<glib::Bytes> {
    pub(super) fn read(rgb: impl Fn(usize, usize) -> [u8; 3]) -> Self {
        Self(std::array::from_fn(|i| {
            // The overlap keeps the sampler away from transparent borders.
            let rows = JOINTS[i + 1] - JOINTS[i] + 3;
            let mut data = vec![0u8; W * rows * 4];
            for (dy, row) in data.as_chunks_mut::<{ 4 * W }>().0.iter_mut().enumerate() {
                let y = JOINTS[i] + dy;
                let (left, right) = (line(y, LEFT), line(y, RIGHT));
                // Keep a narrow margin for interpolation along the ink edge.
                let right = right - 4;
                for x in left..right {
                    let [r, g, b] = rgb(x, y);
                    // Exclude the baked equalizer reflected next to the neck.
                    if y < 1425 && x < left + 24 && (b < 14 || (r > 81 && g / 2 > b)) {
                        continue;
                    }
                    let a = ((right - x) as f32 / 20.).min(1.);
                    let a = if y > 1493 { a.min((x - left) as f32 / 8.) } else { a };
                    let off = (x - X) * 4;
                    row[off..off + 4].copy_from_slice(&[r, g, b, (255. * a).round() as u8]);
                }
            }
            glib::Bytes::from_owned(data)
        }))
    }

    #[allow(dead_code)]
    pub(super) fn upload(self) -> Breath<gdk::MemoryTexture> {
        Breath(self.0.map(|data| {
            gdk::MemoryTexture::new(W as i32, (data.len() / (W * 4)) as i32, gdk::MemoryFormat::R8g8b8a8, &data, W * 4)
        }))
    }
}

#[allow(dead_code)]
impl Breath<gdk::MemoryTexture> {
    pub(super) fn paint(&self, snap: &gtk::Snapshot, lift: f32) {
        let [neck, top, bottom, arm] = JOINTS.map(|j| j as f32);
        let pose = [neck, top - lift, bottom - lift, arm];
        for (i, texture) in self.0.iter().enumerate() {
            let h = pose[i + 1] - pose[i];
            let scale = h / (JOINTS[i + 1] - JOINTS[i]) as f32;
            snap.append_texture(texture, &Rect::new(X as f32, pose[i], W as f32, h + scale * 3.));
        }
    }
}

#[test]
fn lift_is_gentle_and_the_moving_plate_stays_under_the_front_lock() {
    let mut old = 0.;
    let mut max = 0_f32;
    for i in 0..6000 {
        let h = lift(i as f32 / 200.);
        assert!((0.0..7.).contains(&h));
        assert!((h - old).abs() < 0.04);
        max = max.max(h);
        old = h;
    }
    assert!(max > 6.);
    let plate = Breath::read(|_, _| [172, 134, 97]);
    let opacity = |x: usize, y: usize| {
        let i = JOINTS.partition_point(|&j| j <= y) - 1;
        plate.0[i][4 * ((y - JOINTS[i]) * W + x - X) + 3]
    };
    assert_eq!(opacity(2980, 1471), 255);
    assert_eq!(opacity(3218, 1355), 255);
    assert_eq!(opacity(3129, 1603), 255);
    assert_eq!(opacity(3349, 1289), 0);
    assert_eq!(opacity(3417, 1484), 0);
    assert_eq!(opacity(3420, 1484), 0);
    assert_eq!(opacity(3150, 1716), 0);
    assert_eq!(opacity(2925, 1382), 0);
}
