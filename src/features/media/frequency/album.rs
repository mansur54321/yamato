//! One light arrangement per bundled print, in the original aspect ratio.

use gtk::prelude::SnapshotExt;

use super::paint::{Frame, along, seed, wave};

pub(super) struct Design {
    pub file: &'static str,
    pub motif: &'static str,
    pub size: (i32, i32),
    pub trace: Option<fn([i16; 3]) -> i16>,
    pub paint: fn(&Frame),
}

const fn print(file: &'static str, size: (i32, i32), motif: &'static str, paint: fn(&Frame)) -> Design {
    Design { file, size, motif, paint, trace: None }
}

impl Design {
    const fn trace(mut self, select: fn([i16; 3]) -> i16) -> Self {
        self.trace = Some(select);
        self
    }
}

pub(super) static PRINTS: &[Design] = &[
    print("akane/walls/Tower at Sunset - 266186.jpg", (4224, 2376), m!("Tower lighting and lights in the windows"), tower)
        .trace(|[r, g, b]| (r.max(g).max(b) - 121) * 3),
    print("akane/walls/Red City - 247074.jpg", (2646, 1488), m!("Light in the upside-down city"), city)
        .trace(|[r, g, b]| (r - g.max(b) - 21) * 3),
    print("akane/walls/Night Flight - 321329.jpg", (6000, 3000), m!("Neon and light trails"), flight)
        .trace(|[r, g, b]| (r.max(b) - g.min(b) - 20) * 2 + (r.max(b) - 170) * 2),
    print("akane/walls/Crossing in the Rain - 275030.jpg", (3857, 2000), m!("Drops on umbrellas and reflections"), crossing),
    print("dmc/walls/Red Horizon - 3935xy.jpg", (3840, 2160), m!("Sunset light and sparks"), horizon)
        .trace(|[r, g, _]| (r.min(g * 3) - 117) * 2),
    print("dmc/walls/Wings - mdzmg9.jpg", (2560, 1080), m!("Wave from the center to the wing tips"), wings)
        .trace(|[r, g, b]| (r.max(g).max(b) - r.min(g).min(b) - 30) * 3),
    print("dmc/walls/Neon City - 73911e.jpg", (6399, 3600), m!("Neon, sparks and brake lights"), neon),
    print("dmc/walls/Nero - wyoqjq.jpg", (3840, 2160), m!("Embers and street fog"), ash),
    print("fuyu/walls/room.jpg", (3840, 1629), m!("Candle, steam over the cup and fairy lights"), hearth)
        .trace(|[r, g, b]| (r - b - 24) * 3 + g - 80),
    print("fuyu/walls/street.jpg", (3840, 1629), m!("Lights in the windows and on the Christmas tree"), village),
    print("fuyu/walls/Maple Outside the Window - 248890.jpg", (3236, 2000), m!("Maple leaves and ripples"), maple),
    print("fuyu/walls/Warm Light - 214422.png", (3200, 1800), m!("Lamp, speaker and steam over the mug"), studio),
    print("ii/walls/Summer Tram - 317847.jpg", (4720, 2333), m!("Headlight and glints on the rails"), tram)
        .trace(|[r, g, b]| (g.max(b).max(r) - 157) * 3),
    print("ii/walls/Island in the Sky - 168494.jpg", (3000, 1800), m!("Surf and clouds around the island"), island),
    print("ii/walls/Last Train - 284905.png", (3840, 2160), m!("Sunset glow on the train"), train),
    print("ii/walls/Station - 293553.jpg", (3840, 2160), m!("Headlights and light on the platform"), platform)
        .trace(|[r, g, b]| (r.min(g).min(b) - 120) * 3),
    print("kami/walls/Spring on Paper - 276274.jpg", (3424, 1766), m!("Light through the cherry blossom and petals"), cherry),
    print("kami/walls/Valley - 183789.jpg", (5077, 2521), m!("Loose sheets in the wind and glints in the grass"), valley),
    print("kami/walls/Flooded Garden - 304954.jpg", (4666, 3026), m!("Petals and rings on the water"), garden),
    print("kami/walls/Under the Tree - 174968.png", (3235, 2000), m!("Falling leaves and light in the canopy"), tree),
    print("miku/walls/White Noise - 302716.jpg", (5730, 3125), m!("Pink arc of the headphones and the 01 mark"), porcelain)
        .trace(|[r, g, b]| (2 * r + b - 3 * g - 37) * 5),
    print("miku/walls/First Sound - 209351.png", (2560, 1440), m!("Star and pink arcs"), sound)
        .trace(|[r, g, b]| (r.min(b) - g - 23) * 4),
    print("miku/walls/Constellation - 289198.jpg", (9961, 5751), m!("Star orbits and a reflection"), stars)
        .trace(|[r, g, b]| (b.max(r).max(g) - 96) * 3),
    print(super::FILE, (4090, 2182), m!("Wind, breath and a spectrum in the headphone"), frequency),
    print("nagi/walls/Far Shore - 309571.jpg", (2560, 1440), m!("Distant light and glints on the waves"), shore),
    print("nagi/walls/Starry Lake - 248891.jpg", (3840, 2160), m!("Fire in the boat and rings on the lake"), lake),
    print("nagi/walls/Piano by the Window - 310093.png", (4174, 2352), m!("Piano keys and moonlight"), piano),
    print("nagi/walls/Shrine at Dusk - 189358.jpg", (4268, 2401), m!("Paper lanterns and fireflies"), shrine),
    print("shinigami/walls/Double - 95y851.png", (3840, 2160), m!("Ink shadows and feathers"), shadow)
        .trace(|[r, g, b]| (75 - r.max(g).max(b)) * 8),
    print("shinigami/walls/Shadow - d5v52m.jpg", (2560, 1440), m!("Light along the outline of the letter L"), letter)
        .trace(|[r, g, b]| (r.min(g).min(b) - 67) * 4),
    print("shinigami/walls/Black Notebook - 4vgv95.jpg", (2560, 1440), m!("Red glow on the white lines"), ink)
        .trace(|[r, _, _]| (r - 110) * 2),
    print("shinigami/walls/Apple - nkjxmq.jpg", (2560, 1440), m!("Light from the apple and golden rays"), apple)
        .trace(|[r, g, b]| (r - g.max(b) - 40) * 3),
    print("sumi/walls/Volcano - 5d2pg3.jpg", (3676, 2298), m!("Snowy peak and ripples"), fuji)
        .trace(|[r, _, _]| (r - 92) * 3),
    print("sumi/walls/Above the Clouds - md3vv1.jpg", (5120, 2880), m!("Mist and silvery ridges"), peaks)
        .trace(|[r, _, _]| (r - 84) * 3),
    print("sumi/walls/Behind the Glass - pk98lm.jpg", (5000, 2571), m!("Drops on the window pane"), pane),
    print("sumi/walls/City Lines - zx9z8j.jpg", (3840, 2160), m!("Running light on the facades"), towers)
        .trace(|[r, _, _]| (r - 61) * 3),
    print("yoru/walls/Milky Way - 314510.jpg", (3000, 1800), m!("Shooting stars and light on the water"), galaxy),
    print("yoru/walls/Window to the Universe - 193653.jpg", (3600, 1800), m!("Stars beyond the window frames"), cosmos)
        .trace(|[r, g, b]| (b.max(g).max(r) - 48) * 4),
    print("yoru/walls/Sleeping City - 236712.jpg", (3500, 1500), m!("Moths and light from the windows"), sleeping),
    print("yoru/walls/Quiet Shore - 150952.jpg", (3035, 1358), m!("Glow of the surf"), coast),
    print("yuki/walls/White City - 278969.jpg", (2897, 1225), m!("Blizzard and tower lights"), citadel)
        .trace(|[r, _, _]| (192 - r) * 4),
    print("yuki/walls/Forest at Midnight - 249150.png", (2667, 1500), m!("Moonbeams and snowflakes"), forest),
    print("yuki/walls/First Night of the Year - 289581.png", (4090, 1425), m!("Lantern light on the snow"), lanterns),
    print("yuki/walls/Lantern in the Snow - 193589.jpg", (3000, 1687), m!("Lantern light and golden glints"), birds)
        .trace(|[r, g, b]| (r.min(g).min(b) - 161) * 3),
];

// Pinpoints in the sky. The highlights on the hair and face are not stars.
pub(super) const SKY: &[(f32, f32)] = &[
    (36., 134.),
    (141., 106.),
    (149., 177.),
    (259., 143.),
    (285., 56.),
    (401., 161.),
    (440., 89.),
    (264., 163.),
    (521., 127.),
    (573., 49.),
    (616., 145.),
    (650., 119.),
    (48., 198.),
    (66., 246.),
    (911., 108.),
    (928., 164.),
    (960., 155.),
    (566., 206.),
    (538., 248.),
];

fn frequency(f: &Frame) {
    let v = 0.22 * f.m.energy() + 0.78 * f.m.high;
    for (i, &at) in SKY.iter().enumerate() {
        let k = wave(at.0 * 0.014 - f.m.turns * std::f32::consts::TAU + seed(i as u32)).powi(3);
        f.spark(at, 3.4 + 9. * v, 0xffea89, k * v * 0.79);
    }
}

// Akane
fn tower(f: &Frame) {
    let t = f.clock();
    let v = 0.27 + 0.56 * f.low();
    f.haze((774., 289.), (115., 49.), 0xff8216, v * 0.63);
    f.spark((776., 122.), 10. + f.air() * 14., 0xff3825, 0.32 + wave(t * 3.8).powi(6) * 0.57);
    f.masked(|| {
        f.haze((776., 323. - (t * 0.38).fract() * 245.), (39., 65.), 0xffeb8c, v + 0.1);
        for i in 0..7 {
            let k = 0.5 * wave(1.4 * t + i as f32 * 0.91) + 0.89 * f.bin(6 - i, 7);
            f.haze((343., 151. + 26. * i as f32), (82., 14.), 0x94ebff, k * (0.21 + f.m.mid * 0.65));
        }
    });
    f.haze((875., 476.), (40., 68.), 0xfca039, 0.12 + 0.4 * f.m.tail);
    f.rain((0., 1000.), 331., 53, 0xbddfff);
}

fn city(f: &Frame) {
    let t = f.clock();
    f.masked(|| {
        for i in 0..5 {
            let d = (t * 0.21 + seed(i)).fract();
            let x = [361., 472., 562., 660., 783.][i as usize];
            f.haze((x + d * 73., d * 305.), (55., 69.), 0xff2811, (0.42 + 0.57 * f.low()) * 4. * d * (1. - d));
        }
    });
    // The architecture is suspended upside down. Cold reflected light
    // comes from below, in opposition to the red light from above.
    for p in [(372., 508.), (441., 519.), (479., 534.)] {
        f.haze(p, (23., 45.), 0xb3d4ff, 0.17 + 0.46 * f.m.mid);
    }
    f.embers((487., 256.), (326., 206.), 14, 0xf94b28);
    f.trail((501., 86.), (602., 275.), t * 0.32, 0.55, 0xff6045, 0.23 + f.air() * 0.57);
}

fn flight(f: &Frame) {
    let t = f.clock();
    f.masked(|| {
        f.haze((285., 235. - 250. * (0.32 * t).fract()), (106., 60.), 0xff245b, 0.38 + f.low() * 0.48);
        f.haze((399., 127.), (58., 126.), 0x94faff, 0.12 + 0.5 * f.m.mid);
    });
    f.haze((202., 139.), (87., 23.), 0xc3e9ff, 0.24 + f.air() * 0.43);
    f.haze((368., 249.), (30., 48.), 0xff457d, 0.15 + 0.33 * f.m.tail);
    for i in 0..16 {
        let y = 267. + seed(i) * 260.;
        let x = 150. + seed(i + 25) * 425.;
        f.trail(
            (x, y),
            (x - 269., y + 82.),
            t * (0.31 + seed(i + 87) * 0.52) + seed(i + 51),
            0.08 + seed(i + 92) * 0.18,
            0x99d7ff,
            0.19 + 0.35 * f.air(),
        );
    }
    f.trail((873., 302.), (522., 473.), t * 0.64, 0.28, 0x81fcff, 0.38 + f.m.mid * 0.49);
}

fn crossing(f: &Frame) {
    let t = f.clock();
    f.rain((0., 1000.), -32., 79, 0xb2e1ff);
    f.haze((743., 69.), (83., 57.), 0xff67af, 0.21 + f.low() * 0.44);
    f.haze((519., 107.), (77., 47.), 0x6cdeff, 0.12 + f.m.mid * 0.35);
    // Follow the perspective of the wet zebra crossing and the ribs of the umbrellas.
    for (i, y) in [329., 351., 381., 417., 466., 508.].iter().copied().enumerate() {
        let k = wave(t * 2.1 - i as f32 * 0.84);
        f.haze((537. + k * 13., y), (46. + k * 28., 8.), 0xabf0ff, 0.09 + (0.22 + 0.22 * f.m.mid) * k);
        f.haze((656. - i as f32 * 8., y), (33., 8.), 0xff4c9c, (1. - k) * (0.21 + 0.4 * f.low()));
    }
    for (i, (a, b)) in [
        ((221., 28.), (320., 422.)),
        ((118., 73.), (61., 425.)),
        ((641., 110.), (575., 272.)),
        ((565., 108.), (637., 437.)),
    ]
    .into_iter()
    .enumerate()
    {
        f.trail(a, b, t * (0.21 + 0.064 * i as f32) + seed(i as u32), 0.10, 0xc8e6ff, 0.32 + f.air() * 0.43);
    }
}

// DMC
fn horizon(f: &Frame) {
    let sun = 0.13 + 0.08 * wave(f.t * 0.69) + 0.36 * f.low();
    f.masked(|| {
        let x = 505. + 176. * (f.clock() * 0.79).sin();
        f.haze((x, 307.), (191., 101.), 0xffdd67, sun);
        f.haze((504., 264.), (234., 63.), 0xff831b, 0.27 * f.m.tail);
    });
    f.embers((176., 403.), (248., 195.), 13, 0xffbc49);
    f.embers((844., 361.), (211., 185.), 10, 0xff8c29);
}

fn wings(f: &Frame) {
    let t = f.clock();
    let v = 0.29 + 0.63 * f.low();
    f.masked(|| {
        for sign in [-1., 1.] {
            for (offset, color) in [(0., 0xff280b), (0.36, 0xa1ffff)] {
                let progress = (t * 0.24 + offset).fract();
                let at = (500. + sign * (36. + progress * 254.), 286. - progress * 239.);
                f.haze(at, (87., 130.), color, 4. * progress * (1. - progress) * (0.33 + 0.57 * f.m.mid));
            }
        }
    });
    for d in [-1., 1.] {
        f.haze((500. + 75. * d, 231.), (83., 91.), 0xff001d, 0.26 * v);
        f.haze((500. + 208. * d, 129.), (65., 131.), 0x16ddff, 0.07 + f.air() * 0.18);
    }
    f.spark((500., 298.), 36. + 65. * v, 0xff7aa4, v);
    f.haze((500., 304.), (13., 44. + 29. * f.m.bass), 0xffdee5, v);
}

fn neon(f: &Frame) {
    let t = f.clock();
    let brake = 0.25 + 0.52 * f.low();
    for p in [(822., 443.), (704., 451.), (537., 511.)] {
        f.haze(p, (39., 21.), 0xff2712, brake);
        f.haze(p, (51., 1.7), 0xff8341, 0.61 * brake);
    }
    f.haze((375., 435.), (68., 41.), 0x36e8ff, 0.11 + 0.4 * f.m.mid);
    f.streak((45., 174.), (224., 316.), 45., 0xf20b68, 0.12 + 0.32 * f.m.tail);
    for i in 0..26 {
        let y = seed(i) * 495.;
        let x = if i % 2 == 0 { 0. } else { 782. };
        f.trail(
            (x, y),
            (x + 230., y + 162.),
            t * (0.21 + 0.45 * seed(i + 192)) + seed(i + 27),
            0.065,
            0xff7529,
            0.37 + 0.56 * f.air(),
        );
    }
}

fn ash(f: &Frame) {
    let t = f.clock();
    let tint = 0.09 + 0.35 * f.low() + 0.075 * wave(t * 1.3);
    f.haze((482., 98.), (139., 91.), 0xd14c77, tint);
    // Two layers of low, slow street fog.
    for i in 0..6 {
        let softness = seed(i);
        let x = 314. + (i as f32 * 73.) + 74. * (f.t * (0.21 + softness * 0.12) + i as f32).sin();
        f.haze((x, 451. + seed(i + 39) * 49.), (108., 17. + softness * 22.), 0x7eb6d7, 0.065 + 0.105 * f.m.tail);
    }
    f.embers((187., 454.), (125., 276.), 12, 0xff7d4c);
    f.embers((808., 407.), (176., 331.), 13, 0xffab63);
    f.streak((256., 351.), (356., 294.), 3.8, 0xb3dcff, 0.11 + 0.55 * f.air());
}

// Fuyu. Keep the existing seasonal snow and pointer bokeh separate.
fn steam(f: &Frame, cup: (f32, f32), h: f32) {
    for i in 0..14 {
        let d = (f.t * 0.23 + i as f32 / 14.).fract();
        let sway = (f.t * 1.43 + d * 7.1).sin() * (1. + d * 6.);
        let at = (cup.0 + d * 13. + sway, cup.1 - h * d);
        f.haze(at, (4. + 7. * d, 7. + 8. * d), 0xfff4da, (1. - d) * d * (0.25 + 0.16 * f.m.tail));
    }
}

fn hearth(f: &Frame) {
    let bulbs = [
        (134., 41.),
        (162., 72.),
        (191., 92.),
        (223., 104.),
        (254., 108.),
        (287., 102.),
        (312., 88.),
        (330., 99.),
        (367., 118.),
        (406., 125.),
        (440., 121.),
        (469., 111.),
        (496., 94.),
        (521., 95.),
        (554., 109.),
        (592., 120.),
        (636., 124.),
        (678., 114.),
        (715., 98.),
        (749., 96.),
        (784., 109.),
        (827., 116.),
        (870., 115.),
        (909., 104.),
        (943., 87.),
    ];
    for (i, p) in bulbs.into_iter().enumerate() {
        let k = 0.58 * wave(f.clock() * 2.7 - i as f32 * 0.57).powi(3) + 0.8 * f.bin(i, bulbs.len());
        let color = [0xffbc29, 0xff340e, 0xafff56, 0xffba34][i % 4];
        f.dot(p, 13. + 16. * k, color, k * (0.47 + 0.46 * f.m.mid));
        f.dot(p, 5., 0xffefab, k * (0.52 + 0.46 * f.air()));
    }
    let light = wave(f.t * 11.3) * 0.12 + wave(f.t * 4.3) * 0.2 + 0.56 * f.low();
    f.dot((562., 268.), 24. + light * 30., 0xffa216, 0.38 + 0.39 * light);
    f.haze((562. + (f.t * 7.).sin(), 264. - light * 3.), (3.1, 8. + 3. * light), 0xfffce4, 0.93);
    f.masked(|| f.dot((252., 404. - (0.24 * f.clock()).fract() * 179.), 76., 0xffe666, 0.41 + f.air() * 0.42));
    steam(f, (406., 264.), 47.);
}

fn village(f: &Frame) {
    let t = f.clock();
    let bass = f.low();
    for (i, p) in
        [(26., 265.), (97., 142.), (195., 193.), (317., 205.), (419., 246.), (713., 283.), (785., 284.), (867., 136.)]
            .into_iter()
            .enumerate()
    {
        f.haze(p, (26., 43.), 0xffab3a, 0.15 + wave(t * 1.43 + i as f32 * 1.21) * (0.26 + 0.36 * f.m.mid));
    }
    for i in 0..21 {
        let a = (i as f32 / 20.) * 2. - 1.;
        let pos = (497. + 175. * a, 151. - 41. * a * a - 5. * a);
        let chase = wave(t * 2.58 - i as f32 * 0.39).powi(5);
        f.dot(pos, 11., 0xffce60, chase * (0.46 + 0.4 * f.air()));
    }
    f.spark((608., 179.), 15. + 12. * f.air(), 0xffc556, 0.64 + 0.32 * wave(t * 3.));
    f.dot((607., 277.), 66., 0xff8827, 0.1 + 0.32 * f.m.tail);
    f.dot((275., 236.), 44. + 28. * bass, 0xffa239, 0.21 + 0.53 * bass);
    f.haze((276., 359.), (126., 24.), 0xffb553, 0.09 + 0.28 * f.m.tail);
}

fn maple(f: &Frame) {
    let sun = 0.26 + 0.14 * wave(f.t * 1.19) + 0.49 * f.low();
    f.leaves((432., 146.), (345., 66.), (-94., 295.), 0xec3910, 14);
    f.haze((376., 327.), (205., 5.), 0xffc577, sun * 0.81);
    f.dot((376., 327.), 62. + sun * 53., 0xffdb78, sun * 0.61);
    f.water((427., 463.), (99., 34.), 0xffedde, 0.46 + 0.49 * f.air());
    f.haze((389., 540.), (65., 32.), 0xffda84, 0.11 + 0.26 * f.m.tail);
}

fn studio(f: &Frame) {
    let warm = 0.22 + 0.07 * wave(f.t * 0.84) + 0.47 * f.m.mid;
    f.haze((412., 213.), (86., 111.), 0xffcf53, warm);
    f.haze((430., 410.), (107., 41.), 0xffcb67, warm * 0.52);
    f.dot((222., 192.), 18., 0xffcf63, 0.27 + 0.51 * f.air());
    f.haze((187., 293.), (18., 10.), 0xc3ff67, 0.19 + 0.47 * f.air());
    // A faint excursion of the woofer, the tweeter and its brass trim.
    f.ring((307., 286.), (25. + f.low() * 3., 40. + f.low() * 4.), 0xffb054, 0.09 + 0.49 * f.low());
    f.dot((308., 286.), 19., 0xffb358, 0.35 * f.m.bass);
    f.haze((324., 210.), (17., 23.), 0xffca74, f.air() * 0.28);
    f.embers((443., 351.), (131., 182.), 14, 0xffdd8c);
    steam(f, (483., 401.), 65.);
}

// ii
fn tram(f: &Frame) {
    let t = f.clock();
    f.haze((826., 297.), (53., 35.), 0xffb13f, 0.28 + 0.53 * f.low());
    f.haze((832., 297.), (46., 2.2), 0xfffad4, 0.19 + 0.73 * f.m.mid);
    // Only the strip of glass above the passengers picks up the sky.
    f.masked(|| {
        let at = along((382., 180.), (630., 150.), (0.16 * t).fract());
        f.haze(at, (43., 16.), 0xefffff, 0.39 + 0.37 * f.air());
    });
    f.trail((382., 149.), (755., 86.), t * 0.17, 0.20, 0xc1f4ff, 0.54 + 0.41 * f.air());
    f.trail((734., 387.), (992., 459.), t * 0.28, 0.23, 0xfff19c, 0.46 + 0.37 * f.m.tail);
    f.spark((754., 70.), 17., 0xffefbf, 0.22 + 0.42 * f.air());
    f.water((81., 367.), (108., 109.), 0x8dddfd, 0.34 + 0.35 * f.m.mid);
}

fn island(f: &Frame) {
    // The little cloud belt circles behind the island for half an orbit.
    let t = f.clock();
    for i in 0..7 {
        let a = t * 0.29 + i as f32 * 0.058;
        let x = 491. + 155. * a.cos();
        let y = 192. + 26. * a.sin();
        let vis = if a.sin() < 0. { ((x - 493.).abs() / 32. - 2.75).clamp(0., 1.) } else { 1. };
        f.haze((x, y), (19., 4.), 0xedffff, vis * (0.22 + f.m.mid * 0.25));
    }
    for i in 0..4 {
        let d = (t * 0.103 + i as f32 * 0.25).fract();
        let y = 369. + d * d * 93.;
        f.haze((505., y), (585., 3. + d * 6.), 0xe5ffff, d * (1. - d) * (0.86 + 1.6 * f.low()));
    }
    f.water((408., 372.), (452., 68.), 0xffffff, 0.52 + 0.43 * f.air());
    f.water((843., 371.), (127., 53.), 0xffffff, 0.43 + 0.51 * f.m.mid);
    f.dot((468., 77.), 97., 0xd7fb7f, 0.12 + 0.23 * f.m.tail);
}

fn train(f: &Frame) {
    let t = f.clock();
    let sun = 0.25 + 0.1 * wave(f.t * 0.83) + 0.49 * f.low();
    f.haze((533., 413.), (105., 65.), 0xff701e, sun);
    f.streak((222., 220.), (548., 433.), 4.9, 0xffb357, 0.16 + sun * 0.75);
    f.trail((522., 419.), (34., 126.), t * 0.147, 0.35, 0xffc887, sun);
    for (i, at) in [(460., 367.), (518., 369.), (582., 372.)].into_iter().enumerate() {
        f.haze(at, (23., 10.), 0xffbc5a, (0.4 + 0.56 * f.m.mid) * wave(t * 2.6 - i as f32 * 1.8));
    }
    f.trail((774., 388.), (999., 286.), t * 0.094, 0.21, 0xffddbc, 0.44 + 0.37 * f.air());
    f.embers((542., 468.), (152., 121.), 15, 0xffb567);
}

fn platform(f: &Frame) {
    let t = f.clock();
    for at in [(404., 290.), (492., 287.)] {
        f.haze(at, (26., 15.), 0xffad51, 0.23 + 0.64 * f.low());
        f.haze(at, (48., 1.5), 0xffeacc, 0.31 + 0.51 * f.m.mid);
    }
    f.masked(|| {
        let x = 117. + wave(t * 0.61) * 688.;
        f.streak((x - 75., 90.), (x, 334.), 58., 0xe8fffe, 0.23 + 0.42 * f.m.mid);
    });
    f.trail((657., 355.), (1., 430.), t * 0.22, 0.32, 0xb9efff, 0.35 + 0.52 * f.air());
    f.trail((800., 315.), (1002., 383.), t * 0.22, 0.29, 0xfce8bd, 0.23 + 0.51 * f.air());
    f.spark((273., 272.), 23., 0xffffff, 0.29 + 0.38 * wave(t * 2.1));
}

// Kami
fn cherry(f: &Frame) {
    let t = f.clock();
    f.leaves((229., 118.), (483., 103.), (-206., 251.), 0xf379a2, 27);
    f.leaves((552., 201.), (243., 71.), (74., 170.), 0xffc1d5, 11);
    let k = 0.08 + 0.29 * f.m.mid;
    f.haze((343. + wave(t * 0.53) * 256., 151.), (164., 79.), 0xff6796, k);
    f.haze((578., 270.), (50., 31.), 0xffd283, 0.2 + 0.28 * f.air());
    f.stars(&[(234., 308.), (416., 335.), (580., 383.), (125., 338.), (704., 302.)], 9., 0xffeb9e);
    f.haze((530., 426.), (234., 16.), 0xffbd74, 0.06 + 0.16 * f.m.tail);
}

fn valley(f: &Frame) {
    let t = f.clock();
    // Follow the flight of the loose sheets and the wind through the grass.
    for i in 0..10 {
        let d = (t * (0.047 + seed(i) * 0.04) + seed(i + 61)).fract();
        let x = 324. + 632. * d;
        let y = 249. - (75. + 123. * seed(i + 12)) * d + 25. * (d * 16. + i as f32).sin();
        let size = 5. + 4.5 * seed(i + 38);
        let opacity = 0.86 * (d * (1. - d) * 6.).min(1.);
        let angle = 41. * (d * 26. + seed(i) * 5.).sin();
        f.snap.save();
        f.snap.translate(&gtk::graphene::Point::new(x, y));
        f.snap.rotate(angle);
        let h = size * (0.08 + 0.51 * wave(t * 2.32 + i as f32));
        f.snap.append_color(
            &super::paint::rgba(0xfff9e7, opacity),
            &gtk::graphene::Rect::new(-size, -h, 2. * size, 2. * h),
        );
        f.snap.restore();
    }
    let x = 582. + (t * 0.139).fract() * 464.;
    f.streak((x - 39., 389.), (x + 31., 312.), 86., 0xffdd75, 0.19 + 0.34 * f.low());
    f.water((450., 323.), (162., 44.), 0xffffce, 0.19 + 0.53 * f.air());
}

fn garden(f: &Frame) {
    f.leaves((373., 28.), (620., 93.), (-324., 443.), 0xf484b7, 28);
    let t = f.clock();
    let spots = [(197., 593.), (382., 586.), (543., 475.), (625., 452.), (703., 465.), (573., 412.), (651., 583.)];
    for (i, &p) in spots.iter().enumerate() {
        let d = (t * (0.4 + 0.08 * seed(i as u32)) + 0.31 * i as f32).fract();
        let r = (if p.1 > 520. { 51. } else { 27. }) * d;
        let k = (1. - d) * (0.64 + 0.36 * f.air());
        f.ring(p, (r, r * 0.37), 0xfffeff, k);
        f.ring(p, (r * 0.64, r * 0.23), 0xffd8fc, k * 0.73);
    }
    f.haze((535., 475.), (60., 16.), 0xff7ada, 0.14 + 0.4 * f.low());
    f.haze((568., 408.), (38., 22.), 0xffeee8, 0.31 + 0.43 * f.m.mid);
}

fn tree(f: &Frame) {
    let sun = wave(f.t * 0.59) * 0.24 + 0.43 * f.m.tail;
    f.leaves((350., 66.), (402., 74.), (-260., 457.), 0x9aa953, 14);
    f.haze((557., 104.), (181., 91.), 0xffdb61, 0.08 + 0.52 * sun);
    for (i, p) in [(429., 17.), (498., 38.), (553., 108.), (638., 46.), (829., 15.), (855., 51.), (950., 61.)]
        .into_iter()
        .enumerate()
    {
        f.dot(p, 8., 0xff532d, (0.37 + 0.54 * f.m.mid) * wave(f.clock() * 1.84 - i as f32 * 0.84));
    }
    f.haze((621., 525.), (103., 17.), 0xeecc73, 0.07 + sun * 0.44);
    f.spark((654., 431.), 14., 0xfff5bb, 0.17 + 0.57 * f.air());
}

// Miku
fn porcelain(f: &Frame) {
    let t = f.clock();
    // Move down the curved pink seam, turn around just before the ear cup.
    let d = wave(t * 2.);
    let seam = (541. + 10. * (d * std::f32::consts::PI).sin() - 24. * d * d, 40. + 155. * d);
    f.masked(|| {
        f.haze((536., 113.), (36., 113.), 0xff318c, 0.19 + 0.62 * f.low());
        f.haze(seam, (28., 42.), 0xfff6fc, 0.81 + 0.19 * f.m.mid);
        f.haze((732., 499.), (41., 33.), 0xff318a, 0.28 + 0.64 * f.m.tail);
    });
    f.dot(seam, 16. + 11. * f.m.mid, 0xff77b5, 0.18 + 0.43 * f.low());
    f.spark((829., 102.), 12., 0xffc6e6, 0.29 + 0.58 * f.air());
    // Cold light travels along the translucent ribbon.
    let p = (t * 0.14).fract();
    let ribbon = (52. + 314. * p, 331. - 58. * p + 101. * p * p);
    f.haze(ribbon, (65., 31.), 0xc3edff, 4. * p * (1. - p) * (0.27 + 0.51 * f.m.mid));
    f.trail((346., 358.), (489., 505.), t * 0.22, 0.27, 0xffffff, 0.39 + 0.61 * f.air());
}

fn sound(f: &Frame) {
    let t = f.clock();
    let star = (288., 183.);
    let v = 0.28 + wave(t * 1.76) * 0.15 + f.low() * 0.55;
    f.dot(star, 68. + v * 60., 0x07eaff, 0.55 * v);
    f.streak((136., 226.), (452., 138.), 3. + 4. * v, 0xf6ffff, v);
    f.streak((243., 123.), (332., 244.), 3. + 3. * v, 0xeaffff, v);
    f.haze((287., 183.), (14. + v * 13., 14. + v * 13.), 0xffffff, 0.48 + v * 0.54);
    f.masked(|| {
        for (a, b, c) in [((639., 102.), (540., 15.), (579., 177.)), ((864., 98.), (950., 9.), (911., 146.))] {
            let d = (t * 0.57).fract();
            let p = if d < 0.5 { along(a, b, d * 2.) } else { along(b, c, d * 2. - 1.) };
            f.streak(a, b, 9., 0xff198b, 0.37 + 0.59 * f.m.mid);
            f.dot(p, 53., 0xffd8f5, 0.54 + 0.46 * f.air());
        }
    });
    for p in [(645., 281.), (855., 284.)] {
        f.spark(p, 11. + 9. * f.m.mid, 0x73faff, 0.32 + f.low() * 0.65);
    }
    f.stars(
        &[(480., 39.), (491., 95.), (534., 141.), (487., 174.), (628., 330.), (500., 394.), (462., 519.), (129., 492.)],
        10.,
        0xa5e9ff,
    );
}

fn stars(f: &Frame) {
    let t = f.clock();
    f.stars(
        &[
            (584., 177.),
            (549., 245.),
            (575., 330.),
            (702., 179.),
            (663., 360.),
            (729., 420.),
            (734., 453.),
            (848., 268.),
            (859., 332.),
            (868., 367.),
            (707., 105.),
            (865., 132.),
        ],
        16.,
        0x9acbff,
    );
    let k = 0.35 + 0.23 * wave(1.4 * t) + f.low() * 0.51;
    f.spark((806., 57.), 16. + 28. * k, 0x9cddff, k);
    f.masked(|| {
        let a = t * 0.77;
        f.haze((749. + 177. * a.cos(), 133. + 67. * a.sin()), (115., 84.), 0xffe7a1, 0.38 + 0.61 * f.m.mid);
    });
    // The two arcs follow the drawn orbits on either side of the print.
    for (i, (x, y, w, h)) in [(565., 215., 34., 78.), (898., 234., 35., 64.)].into_iter().enumerate() {
        let a = t * (0.78 + 0.17 * i as f32) + i as f32;
        let p = (x + w * a.cos() + h * a.sin() * (if i == 0 { -0.37 } else { 0.39 }), y + h * a.sin());
        f.spark(p, 9.4, 0xc8f5ff, 0.31 + 0.32 * wave(a) + 0.34 * f.air());
    }
    f.water((726., 461.), (135., 61.), 0x81baff, 0.19 + 0.46 * f.m.tail);
}

// Nagi
fn shore(f: &Frame) {
    let t = f.clock();
    let sun = 0.34 + 0.11 * wave(t * 0.87) + 0.48 * f.low();
    f.haze((294., 335.), (216., 6.), 0xffd4ba, sun);
    f.dot((294., 335.), 34. + 48. * sun, 0xffc6a7, sun * 0.76);
    f.haze((121., 179.), (22., 63.), 0xffd8ac, 0.09 + 0.53 * f.m.mid);
    for (i, (a, b)) in [((12., 414.), (349., 454.)), ((107., 401.), (442., 426.)), ((245., 515.), (650., 471.))]
        .into_iter()
        .enumerate()
    {
        f.trail(a, b, t * 0.135 + 0.31 * i as f32, 0.46, 0xffddad, 0.42 + 0.49 * f.air());
    }
    f.stars(&[(128., 422.), (242., 445.), (268., 510.), (310., 506.), (324., 500.)], 12., 0xffdeb4);
}

fn lake(f: &Frame) {
    let t = f.clock();
    let v = 0.29 + 0.15 * wave(t * 5.1) + 0.51 * f.low();
    f.dot((484., 243.), 21. + 27. * v, 0xff7222, v);
    f.haze((484., 243.), (34., 5.), 0xffe67a, v);
    f.water((488., 276.), (34., 42.), 0xffac72, 0.21 + 0.6 * f.m.tail);
    for k in 0..3 {
        let phase = (0.215 * t + k as f32 / 3.).fract();
        let r = 74. + phase * 121.;
        f.ring((469., 263.), (r, 8. + 0.19 * (r - 74.)), 0x73d4f8, (1. - phase) * (0.19 + 0.48 * f.m.tail));
    }
    f.stars(
        &[
            (209., 239.),
            (316., 260.),
            (324., 337.),
            (541., 244.),
            (565., 271.),
            (699., 295.),
            (706., 372.),
            (626., 401.),
            (469., 455.),
            (867., 429.),
            (316., 22.),
            (355., 93.),
            (626., 102.),
        ],
        12.,
        0x92dfff,
    );
    f.haze((463., 155.), (129., 10.), 0x9bd9ff, 0.06 + 0.26 * f.m.mid);
}

fn piano(f: &Frame) {
    // Read the whole frequency range from left to right along the keys.
    for i in 0..16 {
        let at = along((287., 377.), (351., 381.), (i as f32 + 0.5) / 16.);
        let k = f.bin(i, 16);
        f.haze(at, (3.3, 1.75 + 4. * k), 0xc9ffff, 0.12 + 0.88 * k);
    }
    let t = f.clock();
    let v = 0.23 + 0.46 * f.low();
    f.haze((351., 439.), (161., 23.), 0x00dbff, 0.48 * v);
    let a = t * 0.84;
    f.spark((347. + 131. * a.cos(), 439. + 17. * a.sin()), 14. + f.m.mid * 9., 0x58f3ff, 0.66 * v + 0.18);
    f.spark((380., 372.), 18., 0xadffff, 0.33 + 0.46 * f.m.mid);
    f.dot((696., 94.), 55., 0x0adfff, 0.12 + 0.28 * f.m.tail);
    f.embers((342., 444.), (90., 168.), 13, 0x74eeff);
    f.stars(&[(620., 215.), (670., 255.), (461., 274.), (610., 343.), (292., 498.)], 9., 0x7ceaff);
}

fn shrine(f: &Frame) {
    for (i, (p, r)) in [((134., 377.), 66.), ((486., 391.), 54.), ((943., 398.), 35.)].into_iter().enumerate() {
        let k = 0.24 + 0.1 * wave(f.t * 2.35 + i as f32) + [f.low(), f.m.mid, f.air()][i] * 0.5;
        f.dot(p, r, 0xff8824, k);
        f.haze(p, (r * 0.29, r * 0.34), 0xffde92, k);
    }
    for (i, x) in [232., 338., 373., 458., 691., 741.].into_iter().enumerate() {
        f.haze((x, if i < 4 { 321. } else { 380. }), (23., 34.), 0xffc159, 0.12 + f.bin(i, 6) * 0.4);
    }
    f.haze((727., 522.), (82., 24.), 0xe4a467, 0.21 * f.m.tail);
    f.embers((378., 415.), (425., 227.), 22, 0xfbe384);
}

// Shinigami. These are the four prints. The existing video and paper
// modes own their own surfaces and do not pass through here.
fn shadow(f: &Frame) {
    let t = f.clock();
    f.masked(|| {
        // Ink running down the silhouette, with the suit left intact.
        let d = (t * 0.133).fract();
        f.streak((305., 603. * d - 106.), (703., 603. * d + 32.), 64., 0x9a3348, 0.23 + 0.48 * f.low());
        f.haze((621., 282.), (44., 215.), 0x41568d, 0.09 + 0.39 * f.m.mid);
    });
    for i in 0..8 {
        let p = (t * (0.056 + seed(i + 11) * 0.058) + seed(i)).fract();
        let lane = if i % 2 == 0 { 225. } else { 794. };
        let x = lane + 111. * (seed(i + 31) - 0.5) + (p * 11. + i as f32).cos() * 43.;
        let y = f.h * p;
        let a = (p * 17. + i as f32).sin() * 16.;
        f.streak(
            (x - a, y - 14.),
            (x + a, y + 14.),
            3. + seed(i) * 3.,
            0x140f22,
            (0.26 + 0.46 * f.air()) * p * (1. - p) * 4.,
        );
    }
}

fn letter(f: &Frame) {
    let t = f.clock();
    let y = 128. + 297. * (t * 0.217).fract();
    f.masked(|| {
        f.haze((494., 262.), (201., 186.), 0xc8f5ff, 0.26 + 0.5 * f.m.mid);
        f.streak((378., y - 18.), (611., y + 18.), 44., 0xffffff, 0.95);
    });
    f.haze((490., y), (92., 13.), 0x95e1ff, 0.08 + 0.24 * f.air());
    // A shallow shaft of light rakes the embossed texture on the right.
    let x = 913. + 46. * (t * 0.39).sin();
    f.streak((x - 38., 24.), (x + 36., 482.), 61., 0x71c6cf, 0.07 + 0.14 * f.m.tail);
}

fn ink(f: &Frame) {
    let t = f.clock();
    let k = 0.47 + 0.39 * f.low() + 0.13 * wave(2. * t);
    f.masked(|| {
        f.haze((464., 201.), (22., 19.), 0xb20018, k);
        for d in [-1., 1.] {
            let at = (464. + d * (322. * (0.24 * t).fract()), 463.);
            f.haze(at, (63., 66.), 0x850016, 0.21 + 0.53 * f.m.mid);
        }
    });
    f.dot((463., 204.), 38., 0xff0d10, k * 0.27);
    for (i, p) in [(387., 449.), (466., 481.), (576., 477.), (653., 461.)].into_iter().enumerate() {
        f.spark(p, 7., 0xd40011, 0.08 + 0.69 * f.bin(i, 4));
    }
}

fn apple(f: &Frame) {
    let t = f.clock();
    let v = 0.22 + 0.54 * f.low() + 0.16 * wave(t * 2.);
    f.masked(|| {
        f.dot((499., 290.), 37., 0xff1003, v);
        for (i, y) in [109., 169., 209., 394., 492.].into_iter().enumerate() {
            let d = (t * 0.19 + 0.17 * i as f32).fract();
            let start = if y < 300. { (258., 137.) } else { (191., 271.) };
            f.haze(along(start, (592., y), d), (85., 38.), 0xffe481, 0.18 + 0.63 * f.bin(i, 5));
        }
    });
    f.dot((499., 287.), 62., 0xff5317, v * 0.39);
    f.spark((504., 282.), 9. + 20. * v, 0xfff4bc, 0.48 + 0.43 * f.m.mid);
    f.embers((375., 291.), (126., 156.), 13, 0xffce70);
}

// Sumi. Use only the cold silver already present in the prints.
fn fuji(f: &Frame) {
    let k = 0.28 + 0.38 * f.m.tail;
    f.masked(|| {
        let d = wave(f.clock() * 0.78);
        f.haze((448. + 118. * d, 279.), (72., 69.), 0xfeffff, k + 0.11);
        f.haze((498., 533.), (48., 74.), 0xebf3ff, k);
    });
    f.water((501., 458.), (51., 110.), 0xc6d5ee, 0.29 + 0.32 * f.m.mid);
    for i in 0..3 {
        let d = (f.clock() * 0.157 + i as f32 / 3.).fract();
        f.ring((501., 478.), (27. + 210. * d, 3. + 18. * d), 0xdbebff, (1. - d) * d * (0.34 + 0.48 * f.low()));
    }
    for i in 0..5 {
        let p = (f.t * 0.026 + seed(i)).fract();
        f.haze((37. + 477. * p, 347. + 11. * (p * 7. + i as f32).sin()), (94., 22.), 0xb7c1ca, p * (1. - p) * 0.51);
    }
}

fn peaks(f: &Frame) {
    // Slow banks at different depths, with the sun touching just the snow.
    for i in 0..13 {
        let a = seed(i + 23);
        let x = 1210. * (f.t * (0.009 + a * 0.013) + seed(i)).fract() - 105.;
        let y = 306. + (f.t * 0.22 + i as f32).sin() * 31. + 68. * (x * 0.006 - 1.).sin();
        f.haze((x, y), (114. + 81. * a, 39. + 57. * a), 0xd8dae2, (0.15 + 0.16 * f.m.tail) * (0.5 + a * 0.6));
    }
    f.masked(|| {
        let x = 94. + wave(f.clock() * 0.36) * 741.;
        f.haze((x, 171.), (169., 92.), 0xf9fcff, 0.14 + 0.32 * f.m.mid);
    });
    f.streak((397., 266.), (638., 90.), 61., 0xecf1fd, 0.04 + 0.12 * f.air());
}

fn pane(f: &Frame) {
    let t = f.clock();
    // Raindrops on three distinct panes, with a gap around the reflection.
    for (lo, hi) in [(18., 105.), (251., 507.), (878., 981.)] {
        for i in 0..13 {
            let p = (t * (0.034 + 0.11 * seed(i)) + seed(i + 59) + lo / 1100.).fract();
            let x = lo + (hi - lo) * seed(i + 33) + 2. * (p * 19. + i as f32).sin();
            let y = 15. + 350. * p;
            let k = (4. * p * (1. - p)) * (0.29 + 0.44 * f.air());
            f.haze((x, y - 13.), (0.82, 17.), 0xe3f2ff, k * 0.64);
            f.haze((x, y), (1.5, 2.6), 0xffffff, k);
            f.dot((x + 0.35, y + 1.), 1.17, 0x304355, k * 0.57);
        }
    }
    f.haze((722., 27.), (105., 33.), 0xffa1aa, 0.08 + 0.22 * f.m.mid);
    f.streak((243., 383.), (540., 383.), 4., 0xebf7ff, 0.23 + 0.55 * f.m.tail);
}

fn towers(f: &Frame) {
    let t = f.clock();
    f.masked(|| {
        for i in 0..3 {
            let d = (0.125 * t + i as f32 / 3.).fract();
            let at = 448. * d * d;
            let k = d * (1. - d) * (1.17 + 2.2 * f.bin(i, 3));
            f.streak((501. - at, 216. - at * 0.68), (501. - at, 215.), 10. + 63. * d, 0xf3f7ff, k);
            f.streak((547. + at, 210.), (547. + at, 232. + at * 0.89), 12. + 66. * d, 0xcddfeb, k);
            f.streak((400. - at, 229.), (400. - at, 279. + at * 0.52), 9. + 38. * d, 0xf6f7fb, k * 0.71);
        }
    });
    f.haze((522., 214.), (41., 67.), 0xffffff, 0.23 + 0.38 * f.low());
    f.trail((0., 238.), (500., 216.), t * 0.158, 0.29, 0xeaf2ff, 0.37 + 0.54 * f.m.mid);
}

// Yoru
fn galaxy(f: &Frame) {
    let t = f.clock();
    f.stars(
        &[
            (61., 390.),
            (208., 335.),
            (354., 113.),
            (349., 137.),
            (425., 62.),
            (470., 195.),
            (593., 442.),
            (393., 241.),
            (487., 267.),
            (522., 459.),
            (694., 452.),
            (480., 184.),
        ],
        14.,
        0xc4daff,
    );
    f.trail((47., 335.), (207., 335.), t * 0.132, 0.59, 0xd5f8ff, 0.39 + 0.56 * f.air());
    f.trail((151., 387.), (315., 402.), t * 0.171 + 0.37, 0.71, 0xafceff, 0.2 + 0.52 * f.m.mid);
    for i in 0..9 {
        let p = along((108., 56.), (737., 442.), i as f32 / 8.);
        let color = if i % 2 == 0 { 0x7454ed } else { 0xef7cad };
        f.dot(p, 117., color, 0.055 * wave(t * 0.8 - i as f32) + 0.19 * f.bin(i, 9));
    }
    f.haze((607., 507.), (112., 10.), 0xacdaff, 0.18 + 0.53 * f.low());
    f.water((610., 513.), (137., 53.), 0xb5ddff, 0.14 + 0.23 * f.m.tail);
}

fn cosmos(f: &Frame) {
    let t = f.clock();
    // The window frames remain black even when the comet passes behind.
    f.masked(|| {
        for i in 0..7 {
            let p = [(240., 70.), (362., 80.), (512., 69.), (522., 163.), (487., 263.), (631., 384.), (724., 419.)][i];
            let k = wave(t * 1.2 - i as f32) * 0.17 + f.bin(i, 7) * 0.37;
            f.haze(p, (101., 101.), if i % 2 == 0 { 0x42c5ff } else { 0x7a62ff }, k);
        }
        f.trail((621., 265.), (493., 309.), t * 0.27, 0.84, 0xc2f8ff, 0.55 + 0.42 * f.m.mid);
    });
    f.spark((493., 309.), 22. + 31. * f.low(), 0xd5fdff, 0.45 + 0.54 * f.low());
    f.stars(
        &[(530., 80.), (403., 241.), (221., 276.), (469., 188.), (693., 310.), (823., 50.), (112., 64.)],
        11.,
        0x85c6ff,
    );
}

fn sleeping(f: &Frame) {
    let t = f.clock();
    let bulbs = [(261., 143.), (281., 144.), (299., 147.), (326., 185.), (588., 151.), (711., 165.), (902., 163.)];
    for (i, p) in bulbs.into_iter().enumerate() {
        let color = if i < 4 { 0xffcd49 } else { 0x79b8ff };
        f.haze(p, (16. + i as f32 * 4., 18.), color, 0.09 + 0.19 * wave(t * 0.97 + i as f32) + 0.42 * f.bin(i, 7));
    }
    let v = 0.33 + 0.13 * wave(t * 1.3) + 0.39 * f.low();
    f.haze((769., 76.), (39., 17.), 0xb3d8ff, v);
    f.haze((695., 378.), (119., 38.), 0x9fc7ff, 0.39 * v);
    for i in 0..19 {
        let d = seed(i);
        let x = 767. + (seed(i + 19) - 0.5) * (29. + 107. * d) + 7. * (t * 0.86 + i as f32).sin() - 14. * d;
        let y = 83. + d * 203. + 14. * (t * 0.76 + i as f32).cos();
        f.dot((x, y), 0.83 + 1.1 * seed(i + 33), 0xc2e3fe, wave(t * 1.33 + i as f32) * (0.39 + 0.31 * f.air()));
    }
}

fn coast(f: &Frame) {
    let t = f.clock();
    f.trail((432., 28.), (181., 86.), t * 0.118, 0.48, 0x6cf7ff, 0.36 + 0.61 * f.air());
    f.trail((636., 36.), (566., 64.), t * 0.144 + 0.6, 0.5, 0xfeffff, 0.27 + 0.47 * f.m.mid);
    // Bioluminescent surf travels up the shallows under the bicycle.
    for i in 0..8 {
        let p = (0.108 * t + seed(i + 93)).fract();
        let at = (i as f32 * 144. + 42. * p, 290. + 121. * p + 9. * (p * 7. + i as f32).sin());
        f.haze(at, (183., 18.), 0x16dcff, p * (1. - p) * (0.53 + 1.26 * f.bin(i as usize, 8)));
    }
    f.water((327., 295.), (309., 75.), 0x45dfff, 0.38 + 0.56 * f.m.mid);
    f.water((808., 379.), (146., 37.), 0xc7fffc, 0.29 + 0.55 * f.air());
    let d = (t * 0.39).fract();
    f.ring((617., 361.), (8. + 53. * d, 1.7 + 10. * d), 0xcbffff, (1. - d) * (0.43 + 0.54 * f.m.tail));
    f.haze((845., 161.), (128., 3.9), 0xffb33e, 0.08 + 0.34 * f.m.bass);
}

// Yuki
fn flurries(f: &Frame, n: u32, wind: f32, strength: f32) {
    for i in 0..n {
        let near = seed(i + 26).powi(2);
        let time = f.t * (0.038 + 0.07 * near) + f.m.drift * 0.034;
        let d = (time + seed(i)).fract();
        let x = (seed(i + 75) * 1000. + wind * d + 13. * (d * 11. + i as f32).sin()).rem_euclid(1000.);
        let y = d * f.h;
        let k = strength * (0.45 + 0.43 * near + 0.28 * f.air()) * (d * (1. - d) * 7.).min(1.);
        f.dot((x, y), 1.34 + 3.47 * near, 0xe9f8ff, k);
    }
}

fn citadel(f: &Frame) {
    let t = f.clock();
    f.masked(|| {
        for (i, p) in
            [(431., 207.), (429., 232.), (641., 121.), (646., 132.), (681., 196.), (684., 215.)].into_iter().enumerate()
        {
            f.haze(p, (8., 12.), 0xffe092, 0.24 + 0.59 * f.bin(i, 6));
        }
    });
    f.haze((488., 276.), (38., 64.), 0xfff5d1, 0.17 + 0.37 * f.low());
    f.haze((465. + 214. * (t * 0.23).sin(), 326.), (271., 47.), 0xf4faff, 0.16 + 0.22 * f.m.tail);
    flurries(f, 86, -148., 0.91);
}

fn forest(f: &Frame) {
    let t = f.clock();
    for i in 0..5 {
        let x = 280. + i as f32 * 41. + 12. * (t * 0.34 + i as f32).sin();
        f.streak(
            (x, 44.),
            (x + 83., 430.),
            12. + 27. * seed(i),
            0x6ea9ff,
            0.075 + 0.12 * wave(t * 0.81 + i as f32) + 0.16 * f.bin(i as usize, 5),
        );
    }
    f.haze((447., 425.), (134., 28.), 0x79daff, 0.14 + 0.4 * f.m.tail);
    f.embers((439., 434.), (246., 112.), 14, 0x6cdeff);
    flurries(f, 59, 28., 0.66);
}

fn lanterns(f: &Frame) {
    let t = f.clock();
    let pools = [(109., 124.), (332., 224.), (416., 253.), (609., 254.), (680., 222.), (876., 125.)];
    for (i, p) in pools.into_iter().enumerate() {
        let k = 0.17 + 0.12 * wave(t * 1.9 - i as f32) + f.bin(i, 6) * 0.35 + f.low() * 0.24;
        let r = [77., 31., 21., 21., 34., 79.][i];
        f.dot(p, r * (1. + 0.43 * k), 0xff8635, k);
        f.haze(p, (r * 0.32, r * 0.19), 0xffefb3, k);
        f.haze((p.0, 297.), (r, 11.), 0xffd287, 0.4 * k);
    }
    f.haze((502., 146.), (118., 43.), 0xffbc88, 0.08 + 0.29 * f.m.tail);
    flurries(f, 74, -21., 0.79);
}

fn birds(f: &Frame) {
    let t = f.clock();
    // The six pools of white already drawn in the snow catch a moving
    // ribbon of gold from the lantern. The figure stays in the original art.
    let lights = [(846., 446.), (623., 460.), (527., 335.), (549., 210.), (643., 145.), (818., 175.)];
    f.masked(|| {
        for (i, at) in lights.into_iter().enumerate() {
            let k = wave(2.46 * t - i as f32 * 1.13).powi(3);
            f.dot(at, 73., 0xffcd6a, k * (0.39 + 0.42 * f.bin(i, 6)));
        }
    });
    let k = 0.23 + 0.07 * wave(t * 6.7) + 0.51 * f.low();
    f.haze((845., 371.), (72. + k * 27., 81. + k * 28.), 0xff7821, k);
    f.haze((850., 381.), (32., 42.), 0xffedbb, 0.53 + 0.32 * f.m.mid);
    f.haze((853., 485.), (92., 26.), 0xffb960, 0.11 + 0.34 * f.m.tail);
    f.embers((866., 489.), (122., 173.), 19, 0xffd879);
    flurries(f, 44, -185., 0.57);
}
