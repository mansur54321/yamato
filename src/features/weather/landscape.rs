//! A lake at the foot of the mountain. The sky, light and precipitation
//! belong to the forecast; the shoreline and vegetation follow the calendar.
use std::cell::RefCell;
use std::collections::HashMap;

use super::sky::rgb;
use gtk::{
    Snapshot,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Season {
    #[default]
    Winter,
    Spring,
    Summer,
    Autumn,
}

impl Season {
    pub fn at(month: u32, latitude: f64) -> Self {
        let local = if latitude < 0. { (month + 5) % 12 + 1 } else { month };
        match local {
            3..=5 => Self::Spring,
            6..=8 => Self::Summer,
            9..=11 => Self::Autumn,
            _ => Self::Winter,
        }
    }

    pub fn sky(self, day: bool) -> (u32, u32, u32) {
        use Season::*;
        match (self, day) {
            (Winter, true) => (0x3e7eae, 0xe1f6ff, 0xffeab0),
            (Winter, false) => (0x101d4c, 0x6bafc9, 0xbaffff),
            (Spring, true) => (0x508ad3, 0xffd6ce, 0xffefb4),
            (Spring, false) => (0x211c54, 0xb889bd, 0xffcee7),
            (Summer, true) => (0x007fb9, 0xa4f4df, 0xffed86),
            (Summer, false) => (0x092748, 0x27a9a8, 0xf6ffd0),
            (Autumn, true) => (0xa34e68, 0xffcc74, 0xffec99),
            (Autumn, false) => (0x291e4c, 0xe3895b, 0xffdf94),
        }
    }
}

fn fill(s: &Snapshot, d: &'static str, color: u32, opacity: f32) {
    thread_local! {
        static PATHS: RefCell<HashMap<usize, gsk::Path>> = RefCell::default();
    }
    PATHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let path = cache
            .entry(d.as_ptr() as usize)
            .or_insert_with(|| gsk::Path::parse(d).expect("weather illustration"));
        s.append_fill(path, gsk::FillRule::Winding, &rgb(color, opacity));
    });
}

fn offset(s: &Snapshot, x: f32, y: f32, scale: f32) {
    s.save();
    s.translate(&Point::new(x, y));
    s.scale(scale, scale);
}

fn pine(s: &Snapshot, x: f32, y: f32, size: f32, day: bool) {
    offset(s, x, y, size);
    fill(
        s,
        "M0 -60 L8 -40 L4 -41 L12 -27 L7 -28 L16 -14 L10 -15 L19 -2 L2 -4 L2 2 L-2 2 L-2 -5 L-18 -3 L-9 -16 L-15 -15 L-7 -29 L-11 -27 L-4 -42 L-7 -41 Z",
        if day { 0x285475 } else { 0x112846 },
        1.,
    );
    fill(
        s,
        "M0 -60 L-7 -41 L-3 -44 L-1 -43 L2 -48 L6 -45 Z M-4 -41 L-12 -26 L-5 -29 L-3 -28 L3 -35 L7 -34 L0 -34 Z M-7 -28 L-16 -14 L-9 -17 L-7 -16 L0 -22 L10 -19 L4 -24 L-4 -23 Z M-10 -15 L-19 -2 L-7 -6 L1 -10 L13 -7 L10 -11 L-5 -10 Z",
        if day { 0xf6fbff } else { 0x91c6e4 },
        1.,
    );
    s.restore();
}

fn winter(s: &Snapshot, day: bool) {
    let snow = if day { 0xf6feff } else { 0xa1d1ee };
    for (x, y, k) in [(329., 102., 1.16), (298., 99., 0.55), (311., 106., 0.92), (241., 113., 0.32)] {
        pine(s, x, y, k, day);
    }
    fill(s, "M240 118 Q280 93 343 94 V153 H217Z", snow, 1.);
    fill(s, "M249 117L249 96 L262 84 L289 85 L302 97 V110 Z", 0x452e42, 1.);
    fill(s, "M249 96 L262 84 V114 L249 117 Z M288 81 H292 V90 H288 Z", 0x81515a, 1.);
    fill(s, "M245 98 L261 81 H290 L306 98 H272 L261 87 Z", 0x1f304d, 1.);
    fill(s, "M244 96 L260 80 Q267 79 273 81 L290 80 L306 95 L274 94 L261 84 L247 97 Z", snow, 1.);
    fill(s, "M253 99 H258 V108 H253 Z M269 100H273V106H269Z M275 100H279V106H275Z M288 100H293V106H288Z", 0xffcd64, 1.);
    fill(s, "M242 113 Q271 105 308 108 L335 122 L340 144 H197 Z", if day { 0xc4dff1 } else { 0x7199c9 }, 1.);
    fill(s, "M203 139 Q247 101 316 109 Q258 110 224 142Z", snow, 0.9);
    pine(s, 337., 131., 1.1, day);
    pine(s, 305., 144., 0.67, day);
    pine(s, 320., 149., 0.88, day);
}

fn tree(s: &Snapshot, season: Season, day: bool, wet: bool) {
    use Season::*;
    let (shadow, body, tip) = match season {
        Spring => (0x942859, 0xea729b, 0xffc4da),
        Autumn => (0x99272c, 0xe45423, 0xffbc45),
        _ => (0x075957, 0x13826b, 0x9bc953),
    };
    let ink = if day { 0x293746 } else { 0x171c37 };
    let light = if day { 1. } else { 0.81 };
    fill(
        s,
        "M318 122 C310 92 331 78 312 55 L318 55 Q328 69 326 82 Q335 71 341 69 V76 Q318 94 339 124Z M322 85 Q309 74 286 78 L270 69 Q295 77 307 74 L300 62 L311 74 L324 77 Z",
        ink,
        1.,
    );
    // Overlapping crowns with a lit upper edge and a cool underside.
    for (x, y, k) in [(334., 64., 1.25), (307., 60., 0.88), (279., 71., 0.63), (294., 70., 0.62), (338., 46., 0.70)] {
        offset(s, x, y, k);
        fill(
            s,
            "M-29 2 Q-27 -8 -20 -8 Q-20 -17 -9 -15 Q-4 -23 5 -16 Q16 -19 18 -9 Q27 -9 28 1 Q24 6 17 4 Q14 10 5 8 Q1 13 -8 8 Q-13 12 -19 6 Q-29 8 -29 2 Z",
            shadow,
            1.,
        );
        fill(
            s,
            "M-30 0 Q-26 -10 -21 -9 Q-19 -17 -9 -15 Q-4 -24 6 -17 Q17 -19 18 -9 Q24 -10 27 -3 Q22 2 16 -2 Q10 5 4 1 Q-2 9 -9 1 Q-13 6 -21 1 L-24 4Z",
            body,
            light,
        );
        fill(
            s,
            "M-29 0 Q-27 -9 -20 -10 Q-17 -18 -9 -15 Q-6 -23 6 -17 L10 -14 L1 -14 L-4 -9 L-12 -10 L-15 -6 L-21 -5 Z M-6 -3 L-1 -6 L3 -4 L-1 -2 Z M-22 5 L-19 2 L-17 4Z",
            tip,
            light,
        );
        s.restore();
    }
    fill(s, "M223 141 Q262 103 293 112 Q315 106 348 102 V150 Z", shadow, 1.);
    fill(s, "M230 137 Q274 92 346 117 Q321 112 297 118 L285 116 L277 120Z", body, 1.);
    for i in 0..17 {
        let x = 254. + ((i * 19) % 85) as f32;
        let y = 112. + ((i * 7) % 24) as f32 + (290. - x).max(0.) * 0.29;
        offset(s, x, y, 0.5 + (i % 4) as f32 * 0.21);
        fill(s, "M-3 0 Q-1 -3 3 -1 Q1 2 -3 0Z M-3 1 L-5 -2 L-1 0 Z", tip, light);
        s.restore();
    }
    if season == Summer && !wet {
        fill(
            s,
            "M122 50 Q132 48 135 53 Q137 46 146 46 Q137 49 136 57 Q130 50 122 50Z M151 36 Q159 37 161 41 Q164 36 171 36 Q164 38 161 44 Z M175 49 Q180 49 182 52 Q186 48 190 49 Q185 50 182 54 Z",
            ink,
            0.9,
        );
    }
}

/// Construct the static cut-outs once per size and forecast. Drawing the
/// opening transition then only translates this node.
pub(super) fn draw(w: f32, h: f32, season: Season, day: bool, wet: bool) -> gsk::RenderNode {
    use Season::*;
    let s = Snapshot::new();
    let (ridge, near, water, shade) = match (season, day) {
        (Winter, true) => (0x83a9c9, 0x35678c, 0x9eddec, 0x4a8fbe),
        (Winter, false) => (0x396094, 0x193658, 0x63accb, 0x234777),
        (Spring, true) => (0x918ac0, 0x5c6192, 0xc2bce8, 0x649ac6),
        (Spring, false) => (0x63568e, 0x332f63, 0xab88bb, 0x3b4782),
        (Summer, true) => (0x55b6b0, 0x19797d, 0x63e1d0, 0x127ea2),
        (Summer, false) => (0x176679, 0x123954, 0x3caaa8, 0x12466a),
        (Autumn, true) => (0xd97156, 0x953e44, 0xffb967, 0xbd5954),
        (Autumn, false) => (0x954b54, 0x4a273e, 0xe78050, 0x552e50),
    };
    let scale = (h / 140.).min(w / 318.);
    s.save();
    s.scale(w / 340., h / 140.);
    fill(&s, "M0 85 L39 67 74 74 119 48 153 83 209 64 234 83 294 48 317 74 340 65 V112 H0 Z", ridge, 0.56);
    fill(
        &s,
        "M0 95 L46 65 94 91 132 74 144 75 176 46 197 65 203 64 222 82 249 91 270 85 296 76 344 86 V111 H0 Z",
        ridge,
        1.,
    );
    fill(&s, "M176 46 L197 65 203 64 222 82 249 91 211 91 199 78 184 70 183 63 Z", near, 0.64);
    fill(
        &s,
        "M151 69 L176 46 197 65 182 58 180 63 173 58 166 65 164 61 Z",
        0xeaffff,
        if season == Winter { 0.86 } else { 0.47 },
    );
    fill(&s, "M0 77 Q75 61 134 87 Q156 85 171 90 L197 97 231 94 275 85 305 86 341 75 V107 H0Z", near, 0.9);
    s.append_linear_gradient(
        &Rect::new(0., 98., 340., 51.),
        &Point::new(0., 98.),
        &Point::new(0., 140.),
        &[gsk::ColorStop::new(0., rgb(water, 1.)), gsk::ColorStop::new(1., rgb(shade, 1.))],
    );
    fill(&s, "M0 88 Q74 79 144 103 L177 108 L123 110 L165 114 132 115 111 121 153 125 82 140 H0Z", near, 0.88);
    fill(&s, "M0 104 L113 109 169 120 142 122 205 142 H0 Z", 0x09162c, 0.54);
    s.restore();
    offset(&s, w - 340. * scale, h - 140. * scale, scale);
    for (i, (x, width)) in
        [(219., 29.), (225., 15.), (207., 26.), (236., 11.), (217., 17.), (211., 6.), (224., 10.), (195., 18.)]
            .into_iter()
            .enumerate()
    {
        s.append_color(
            &rgb(0xfff7e1, if wet { 0.2 } else { 0.72 - i as f32 * 0.055 }),
            &Rect::new(x, 99.8 + i as f32 * 3.4, width, 1.15),
        );
    }
    if season == Winter {
        winter(&s, day);
    } else {
        tree(&s, season, day, wet);
    }
    s.restore();
    if !day && season != Winter {
        s.append_color(&rgb(0x111437, 0.16), &Rect::new(0., 0., w, h + 10.));
    }
    s.to_node().expect("weather landscape")
}

#[cfg(test)]
mod tests {
    use super::Season::{self, *};

    #[test]
    fn local_seasons_cross_calendar_year() {
        let north = [Winter, Winter, Spring, Spring, Spring, Summer, Summer, Summer, Autumn, Autumn, Autumn, Winter];
        for i in 0..12 {
            assert_eq!(Season::at(i as u32 + 1, 52.5), north[i]);
            assert_eq!(Season::at(i as u32 + 1, -33.9), north[(i + 6) % 12]);
        }
    }
}
