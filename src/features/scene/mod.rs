//! Scene: a live wallpaper for styles whose meta.toml has a `[scene]`. Its slides
//! are clips, parts of a clip and pictures of the style; a clip plays once
//! through, a picture stays for a while. An apple of characters (apple.rs)
//! turns over each, where the slide wants it, and leans towards the pointer; it
//! is what leads from one slide to the next: the slide goes dark through a burst
//! of glitch (the colour channels slide apart, bands tear sideways), the apple
//! alone is tossed across the dark to its place over the next, and that comes
//! out of the dark around it under a cross of light. A slide can also come
//! `through` the apple, which grows over the whole screen. Slides that are
//! parts of one clip share its player, and the clip waits in the dark, so none
//! of it is lost. A slide can be shown in characters
//! instead of pixels (`ascii`; a clip frame by frame), or start in pixels and be
//! rewritten into characters by a line sweeping across (`sweep`). Black
//! feathers drift down. All of it sits on the Bottom layer, over the
//! wallpaper and under every window, and takes no input.
//! It runs in a process of its own that the shell keeps (see `Keeper`). Under
//! ordinary windows it goes on (a terminal may be see-through); under a
//! fullscreen one its scene stands still, and when every desktop is under one
//! for a while the process is stopped and the style's own wallpaper is what is
//! left; so it is for as long as game mode is on (features/quick). A clip
//! that cannot be played leaves the slide clear, with that
//! wallpaper under the apple.
//! `yamato msg scene [next|prev|N|hold|on|off|toggle]` drives it by hand.

mod apple;
mod glyphs;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, gdk_pixbuf, gio, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

use self::apple::{Apple, Material, RAMP, SHADES};
use self::glyphs::{Atlas, Batch, Mono, Picture, SAMPLES};
use super::winter::{Rng, layer_window, watch_pointer};
use crate::app::Shell;
use crate::niri::{Backend, Niri};
use crate::style;

/// Seconds a change of slides takes: the old slide goes dark, the apple alone
/// crosses the dark, the new slide comes out of it.
const CHANGE: f32 = 2.0;
/// Seconds a slide takes to go dark, and to come out of the dark.
const DARK: f32 = 0.4;
/// The red of the apple's skin, for a slide seen through it.
const RED: (f32, f32, f32) = (0.78, 0.03, 0.08);
/// Seconds a slide of characters takes to write itself out.
const REVEAL: f32 = 1.3;
/// Seconds the line takes to cross a `sweep` slide, and where in the slide's
/// time it starts.
const SWEEP: f32 = 2.8;
const SWEEP_AT: f32 = 0.4;
const FPS: u32 = 30;
/// How far past the screen's sides a glitch may show the slide: its bands tear
/// up to 140 px sideways.
const SIDE: f32 = 160.0;
/// Seconds a new scene takes to appear.
const FADE: f32 = 0.7;
/// The apple is redrawn this often; characters do not turn any smoother.
const APPLE_HZ: f32 = 15.0;
/// The apple's grid, as a part of the screen's height (and no wider than this
/// part of its width).
const APPLE_SIZE: (f32, f32) = (0.52, 0.34);
/// The scene's process leaves with this when a clip the card was to decode
/// fails; the shell starts it again with `DECODE=software`.
const ON_CPU: i32 = 75;
const DECODE: &str = "YAMATO_SCENE_DECODE";

/// Whether this scene's process decodes its clips on the CPU.
pub fn software_decoding() -> bool {
    std::env::var_os(DECODE).is_some_and(|v| v == "software")
}

/// The apple at a moment: its middle, the width of its grid on screen, how far
/// it has rolled (degrees), and the grid it is drawn in where it comes to rest.
#[derive(Clone, Copy)]
struct Pose {
    x: f32,
    y: f32,
    size: f32,
    roll: f32,
    grid: (usize, usize),
}

/// The size a picture `aspect` wide to tall takes to cover `w` x `h`, on whole
/// pixels, so a clip of the screen's width is not resampled.
fn cover(aspect: f32, w: f32, h: f32) -> (f32, f32) {
    let aspect = if aspect > 0.0 { aspect } else { 16.0 / 9.0 };
    if aspect > w / h { ((h * aspect).round(), h) } else { (w, (w / aspect).round()) }
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub enum Media {
    None,
    Still(gdk::Texture),
    Clip(gtk::MediaFile),
}

/// A slide ready to show.
pub struct Loaded {
    media: Media,
    /// A still in characters, and the node that draws all of them.
    still: Option<(Picture, gsk::RenderNode)>,
}

#[derive(Clone, Copy)]
pub struct Feather {
    x: f32,
    y: f32,
    size: f32,
    speed: f32,
    sway: f32,
    phase: f32,
    depth: f32,
}

fn noise(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9e37_79b1) ^ b.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    (x & 0xffff) as f32 / 65535.0
}

fn mix(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> u32 {
    glyphs::rgba(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t, 1.0)
}

/// A shade of a part of the apple: dark red to red to the pale of a highlight
/// for the skin, cream for the flesh, brown and green above.
fn apple_color(material: Material, shade: u8) -> u32 {
    let s = f32::from(shade) / (SHADES - 1) as f32;
    match material {
        Material::Skin if s < 0.75 => mix((0.46, 0.0, 0.05), (1.0, 0.07, 0.10), s / 0.75),
        Material::Skin => mix((1.0, 0.07, 0.10), (1.0, 0.82, 0.76), (s - 0.75) / 0.25),
        Material::Flesh => mix((0.55, 0.45, 0.25), (1.0, 0.95, 0.78), s),
        Material::Stem => mix((0.28, 0.17, 0.08), (0.75, 0.52, 0.30), s),
        Material::Leaf => mix((0.06, 0.25, 0.07), (0.50, 0.88, 0.38), s),
    }
}

/// Decodes a picture off the main thread: cut to the screen's shape around
/// `focus`, scaled to `size` for the pixels (when wanted) and to the grid's
/// samples for the characters (when `grid` is given).
#[allow(clippy::type_complexity)]
fn decode(
    path: &std::path::Path,
    size: (i32, i32),
    focus: f32,
    pixels: bool,
    grid: Option<(usize, usize)>,
) -> Option<(Option<(glib::Bytes, i32, i32, usize, bool)>, Option<Picture>)> {
    let source = gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let (sw, sh) = (source.width(), source.height());
    let k = (f64::from(size.0) / f64::from(sw)).max(f64::from(size.1) / f64::from(sh));
    let (cw, ch) = (((f64::from(size.0) / k) as i32).clamp(1, sw), ((f64::from(size.1) / k) as i32).clamp(1, sh));
    let cut = source.new_subpixbuf((sw - cw) / 2, ((sh - ch) as f32 * focus.clamp(0.0, 1.0)) as i32, cw, ch);
    let shown = if pixels {
        let scaled = cut.scale_simple(size.0, size.1, gdk_pixbuf::InterpType::Bilinear)?;
        Some((scaled.read_pixel_bytes(), scaled.width(), scaled.height(), scaled.rowstride() as usize, scaled.has_alpha()))
    } else {
        None
    };
    let picture = match grid {
        Some((cols, rows)) => {
            let small = cut.scale_simple(
                (cols * SAMPLES.0) as i32,
                (rows * SAMPLES.1) as i32,
                gdk_pixbuf::InterpType::Bilinear,
            )?;
            let bytes = small.read_pixel_bytes();
            Some(glyphs::picture(&bytes, small.rowstride() as usize, small.n_channels() as usize, false, cols, rows, 4))
        }
        None => None,
    };
    Some((shown, picture))
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Scene {
        pub standalone: Cell<bool>,
        pub spec: RefCell<Rc<style::Scene>>,
        pub mono: RefCell<Option<Rc<Mono>>>,
        pub size: Cell<(i32, i32)>,
        pub loaded: RefCell<HashMap<usize, Rc<Loaded>>>,
        /// The players of the clips in `loaded`, by file: slides that are parts
        /// of one clip share one.
        pub players: RefCell<HashMap<PathBuf, gtk::MediaFile>>,
        pub loading: RefCell<HashSet<usize>>,
        pub cur: Cell<usize>,
        pub prev: Cell<usize>,
        /// The slide to go to once it is loaded.
        pub want: Cell<Option<usize>>,
        /// Seconds into a change of slides; negative when none runs.
        pub change: Cell<f32>,
        /// Seconds the current slide has been on screen.
        pub shown: Cell<f32>,
        pub held: Cell<bool>,
        pub time: Cell<f32>,
        /// `time` at the last draw: nothing is worked out for a hidden scene.
        pub drawn: Cell<f32>,
        /// The pointer from the screen's centre, -1…1, eased towards `aim`.
        pub look: Cell<(f32, f32)>,
        pub aim: Cell<(f32, f32)>,
        /// A burst of glitch between changes: its start, length and strength.
        pub burst: Cell<(f32, f32, f32)>,
        pub next_burst: Cell<f32>,
        pub feathers: RefCell<Vec<Feather>>,
        pub feather: OnceCell<[gsk::Path; 2]>,
        pub apple: RefCell<Apple>,
        /// Cached GSK RenderNode for the 15 Hz apple body + glyphs, keyed by quantized `lit`.
        pub apple_node: RefCell<Option<(u8, gsk::RenderNode)>>,
        pub yaw: Cell<f32>,
        pub apple_due: Cell<f32>,
        /// The clip's frame in characters.
        pub live: RefCell<Option<Picture>>,
        /// The nodes that draw `live`, kept until the next frame is read, and
        /// when that is due.
        pub live_nodes: RefCell<Option<Vec<gsk::RenderNode>>>,
        pub live_due: Cell<f32>,
        /// The characters' ink, for putting `live` together as one mask.
        pub atlas: RefCell<Option<Atlas>>,
        /// The timer that moves the scene; none under a fullscreen window.
        pub tick: RefCell<Option<glib::SourceId>>,
        /// Ticks since the clip gave a frame. While frames come the scene is
        /// drawn with each, at the clip's own even pace, and not by the timer.
        pub quiet: Cell<u8>,
        /// When the scene last moved: the apple's flight is drawn finer than that.
        pub stepped: Cell<Option<Instant>>,
        /// Draws the flight at the screen's own pace.
        pub flight: RefCell<Option<gtk::TickCallbackId>>,
        /// Seconds since the first slide was ready: the scene fades in over the
        /// style's wallpaper.
        pub age: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Scene {
        const NAME: &'static str = "YamatoScene";
        type Type = super::Scene;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Scene {}

    impl WidgetImpl for Scene {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if self.size.replace((width, height)) == (width, height) {
                return;
            }
            // Everything was made for the old size.
            self.loaded.borrow_mut().clear();
            self.players.borrow_mut().clear();
            self.loading.borrow_mut().clear();
            self.live.take();
            self.live_nodes.take();
            let (w, h) = (width as f32, height as f32);
            let mut rng = Rng(0x243f_6a88_85a3_08d3 ^ (width as u64) << 20 ^ height as u64);
            *self.feathers.borrow_mut() = (0..(width / 240).max(4))
                .map(|_| {
                    let depth = rng.next();
                    Feather {
                        x: rng.next() * w,
                        y: rng.next() * h,
                        size: 26.0 + depth * 34.0,
                        speed: 16.0 + depth * 26.0,
                        sway: 20.0 + rng.next() * 50.0,
                        phase: rng.next() * TAU,
                        depth,
                    }
                })
                .collect();
            self.obj().load(self.cur.get());
            if self.change.get() >= 0.0 {
                self.obj().load(self.prev.get());
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            self.drawn.set(self.time.get());
            let slide = obj.visible_slide();
            let glitch = obj.glitch();
            snapshot.push_opacity(f64::from((self.age.get() / FADE).min(1.0)));
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, w, h));
            if glitch < 0.02 {
                obj.draw(snapshot, slide, w, h);
            } else {
                // The slide is built once and put down again for every channel
                // and every band.
                let whole = {
                    let one = gtk::Snapshot::new();
                    obj.draw(&one, slide, w, h);
                    one.to_node()
                };
                // Drawn once into a texture: the renderer otherwise draws the
                // whole slide again offscreen for each channel and band.
                let scale = obj.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale() as f32);
                let whole = match (&whole, obj.native().and_then(|n| n.renderer())) {
                    (Some(node), Some(renderer)) => {
                        // With what lies past the sides, for the bands torn furthest.
                        let (x, wide) = (-SIDE, w + 2.0 * SIDE);
                        let scaled = gsk::TransformNode::new(node, Some(&gsk::Transform::new().scale(scale, scale)));
                        let texture = renderer
                            .render_texture(&scaled, Some(&graphene::Rect::new(x * scale, 0.0, wide * scale, h * scale)));
                        Some(gsk::TextureNode::new(&texture, &graphene::Rect::new(x, 0.0, wide, h)).upcast())
                    }
                    _ => whole,
                };
                let draw = |snapshot: &gtk::Snapshot| {
                    if let Some(node) = &whole {
                        snapshot.append_node(node);
                    }
                };
                // The colour channels slide apart: each drawn alone, shifted, and
                // put together again by taking the lighter.
                let shift = 2.0 + glitch * 18.0;
                let channel = |r: f32, g: f32, b: f32, dx: f32| {
                    let only = graphene::Matrix::from_float([
                        r, 0.0, 0.0, 0.0, 0.0, g, 0.0, 0.0, 0.0, 0.0, b, 0.0, 0.0, 0.0, 0.0, 1.0,
                    ]);
                    snapshot.push_color_matrix(&only, &graphene::Vec4::zero());
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(dx, 0.0));
                    draw(snapshot);
                    snapshot.restore();
                    snapshot.pop();
                };
                snapshot.push_blend(gsk::BlendMode::Lighten);
                snapshot.push_blend(gsk::BlendMode::Lighten);
                channel(1.0, 0.0, 0.0, -shift);
                snapshot.pop();
                channel(0.0, 1.0, 0.0, 0.0);
                snapshot.pop();
                snapshot.pop();
                channel(0.0, 0.0, 1.0, shift);
                snapshot.pop();
                // Bands torn sideways, new ones twenty times a second.
                let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ ((self.time.get() * 20.0) as u64).wrapping_mul(0x1000_0001));
                for _ in 0..(glitch * 7.0).ceil() as usize {
                    let (y, tall) = (rng.next() * h, 4.0 + rng.next() * rng.next() * 110.0);
                    let dx = (rng.next() - 0.5) * 2.0 * glitch * 140.0;
                    snapshot.push_clip(&graphene::Rect::new(0.0, y, w, tall));
                    snapshot.translate(&graphene::Point::new(dx, 0.0));
                    draw(snapshot);
                    snapshot.translate(&graphene::Point::new(-dx, 0.0));
                    snapshot.pop();
                }
                // The cross of light, for the moment the new slide comes into
                // sight: out of the apple, where it lands.
                let change = self.change.get();
                let (prev, cur) = (self.prev.get(), self.cur.get());
                if change >= 0.0 && !obj.through(prev, cur) {
                    let show = obj.unseen(prev, cur).1;
                    let k = (1.0 - (change - show).abs() / 0.25).max(0.0).powi(2);
                    let (across, down) = (h * 0.3 * k, h * 0.24 * k);
                    if across > 0.5 {
                        let landed = obj.mono().and_then(|mono| obj.rest(cur, &mono, w, h));
                        let (cx, cy) = landed.map_or((w / 2.0, h / 2.0), |at| (at.x, at.y));
                        for (dx, (r, g, b), a) in
                            [(-6.0, (1.0, 0.1, 0.15), 0.8 * k), (6.0, (0.1, 0.9, 1.0), 0.8 * k), (0.0, (1.0, 1.0, 1.0), k.sqrt())]
                        {
                            // Bright along the middle, fading to both sides.
                            let beam = [
                                gsk::ColorStop::new(0.0, gdk::RGBA::new(r, g, b, 0.0)),
                                gsk::ColorStop::new(0.36, gdk::RGBA::new(r, g, b, 0.3 * a)),
                                gsk::ColorStop::new(0.5, gdk::RGBA::new(r, g, b, a)),
                                gsk::ColorStop::new(0.64, gdk::RGBA::new(r, g, b, 0.3 * a)),
                                gsk::ColorStop::new(1.0, gdk::RGBA::new(r, g, b, 0.0)),
                            ];
                            let (top, left) = (cy - across / 2.0 + dx, cx - down / 2.0 + dx);
                            snapshot.append_linear_gradient(
                                &graphene::Rect::new(0.0, top, w, across),
                                &graphene::Point::new(0.0, top),
                                &graphene::Point::new(0.0, top + across),
                                &beam,
                            );
                            snapshot.append_linear_gradient(
                                &graphene::Rect::new(left, 0.0, down, h),
                                &graphene::Point::new(left, 0.0),
                                &graphene::Point::new(left + down, 0.0),
                                &beam,
                            );
                        }
                    }
                }
            }
            snapshot.pop();
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Scene(ObjectSubclass<imp::Scene>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Scene {
    fn new(spec: &style::Scene) -> Self {
        let scene: Self = glib::Object::new();
        let imp = scene.imp();
        imp.spec.replace(Rc::new(spec.clone()));
        imp.change.set(-1.0);
        imp.next_burst.set(8.0);
        scene
    }

    fn mono(&self) -> Option<Rc<Mono>> {
        let imp = self.imp();
        if imp.mono.borrow().is_none() {
            let mono = Mono::new(&self.pango_context(), imp.spec.borrow().cell.clamp(6.0, 40.0));
            if mono.is_none() {
                log::warn!("scene: no fixed-width font, no characters");
            }
            imp.mono.replace(mono.map(Rc::new));
        }
        imp.mono.borrow().clone()
    }

    /// Characters across and down the screen.
    fn grid(&self, mono: &Mono) -> (usize, usize) {
        let (w, h) = self.imp().size.get();
        ((w as f32 / mono.cw).ceil() as usize, (h as f32 / mono.ch).ceil() as usize)
    }

    /// The slide on screen: the old one for the first half of a change.
    fn visible_slide(&self) -> usize {
        let imp = self.imp();
        if (0.0..CHANGE / 2.0).contains(&imp.change.get()) { imp.prev.get() } else { imp.cur.get() }
    }

    fn glitch(&self) -> f32 {
        let imp = self.imp();
        let mut glitch = 0.0f32;
        let change = imp.change.get();
        if change >= 0.0 {
            // Strongest as the slide goes out of sight and as the next comes
            // into it; the apple crosses the dark clean.
            let (prev, cur) = (imp.prev.get(), imp.cur.get());
            let (hide, show) = self.unseen(prev, cur);
            let out = if self.through(prev, cur) { 0.0 } else { 1.0 - ((change - hide) / hide).abs() };
            let back = 1.0 - ((change - show) / (CHANGE - show).min(DARK)).abs();
            glitch = out.max(back).max(0.0).powf(0.7);
        }
        let (start, length, strength) = imp.burst.get();
        let at = imp.time.get() - start;
        if length > 0.0 && (0.0..length).contains(&at) {
            glitch = glitch.max(strength * (1.0 - (2.0 * at / length - 1.0).abs()));
        }
        glitch
    }

    /// How much of slide `idx` is in characters, from the left edge: 0 none, 1 all.
    fn characters(&self, idx: usize) -> f32 {
        let imp = self.imp();
        let spec = imp.spec.borrow();
        let Some(slide) = spec.slides.get(idx) else { return 0.0 };
        if slide.sweep && idx == imp.cur.get() {
            let length = self.length(idx);
            let t = ((imp.shown.get() - length * SWEEP_AT) / SWEEP.min(length * 0.35)).clamp(0.0, 1.0);
            return t * t * (3.0 - 2.0 * t);
        }
        if slide.ascii || slide.sweep { 1.0 } else { 0.0 }
    }

    /// The clip of slide `idx`, when it is one and is loaded.
    fn clip(&self, idx: usize) -> Option<gtk::MediaFile> {
        match self.imp().loaded.borrow().get(&idx).map(|l| &l.media) {
            Some(Media::Clip(media)) => Some(media.clone()),
            _ => None,
        }
    }

    /// The part of its clip that slide `idx` is, seconds into it; None for a
    /// picture and for a clip whose length is not known yet.
    fn span(&self, idx: usize) -> Option<(f32, f32)> {
        let length = self.clip(idx).map(|media| media.duration()).filter(|length| *length > 0)? as f32 / 1e6;
        let spec = self.imp().spec.borrow();
        let slide = spec.slides.get(idx)?;
        let from = slide.from.clamp(0.0, length);
        Some((from, slide.to.map_or(length, |to| to.clamp(from, length))))
    }

    /// Seconds slide `idx` stays: a clip its own length, a picture the scene's.
    fn length(&self, idx: usize) -> f32 {
        match self.span(idx) {
            // Not nothing: a slide that starts past the end of its clip.
            Some((from, to)) => (to - from).max(0.1),
            None => self.imp().spec.borrow().every.max(5.0),
        }
    }

    /// Makes slide `idx` ready: a clip opens at once, a picture is decoded off
    /// the main thread.
    fn load(&self, idx: usize) {
        let imp = self.imp();
        let (w, h) = imp.size.get();
        let Some(slide) = imp.spec.borrow().slides.get(idx).cloned() else { return };
        if w <= 0 || h <= 0 || imp.loaded.borrow().contains_key(&idx) || !imp.loading.borrow_mut().insert(idx) {
            return;
        }
        if let Some(path) = &slide.video {
            let player = imp.players.borrow().get(path).cloned();
            let media = player.unwrap_or_else(|| {
                let media = gtk::MediaFile::for_filename(path);
                media.set_muted(true);
                let weak = self.downgrade();
                media.connect_invalidate_contents(move |_| {
                    if let Some(scene) = weak.upgrade() {
                        scene.imp().quiet.set(0);
                        scene.queue_draw();
                    }
                });
                let shown = path.clone();
                let standalone = imp.standalone.get();
                media.connect_error_notify(move |media| {
                    if let Some(e) = media.error() {
                        log::warn!("scene: {}: {e}", shown.display());
                        if standalone && !software_decoding() {
                            log::warn!("scene: leaving to decode on the CPU");
                            leave(ON_CPU);
                        }
                    }
                });
                imp.players.borrow_mut().insert(path.clone(), media.clone());
                media
            });
            if idx == imp.cur.get() && imp.tick.borrow().is_some() {
                if slide.from > 0.0 {
                    media.seek((f64::from(slide.from) * 1e6) as i64);
                }
                media.play();
            }
            imp.loading.borrow_mut().remove(&idx);
            imp.loaded.borrow_mut().insert(idx, Rc::new(Loaded { media: Media::Clip(media), still: None }));
            return;
        }
        let Some(path) = slide.image.clone() else {
            imp.loading.borrow_mut().remove(&idx);
            imp.loaded.borrow_mut().insert(idx, Rc::new(Loaded { media: Media::None, still: None }));
            return;
        };
        let wants_characters = slide.ascii || slide.sweep;
        let mono = if wants_characters { self.mono() } else { None };
        let grid = mono.as_deref().map(|m| self.grid(m));
        let pixels = !slide.ascii || mono.is_none();
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let shown: PathBuf = path.clone();
            let decoded = gio::spawn_blocking(move || decode(&path, (w, h), slide.focus, pixels, grid)).await.ok().flatten();
            let Some(scene) = weak.upgrade() else { return };
            let imp = scene.imp();
            // A screen that changed its size meanwhile asks again by itself.
            if imp.size.get() != (w, h) || !imp.loading.borrow_mut().remove(&idx) {
                return;
            }
            let Some((pixels, picture)) = decoded else {
                log::warn!("scene: cannot read {}", shown.display());
                imp.loaded.borrow_mut().insert(idx, Rc::new(Loaded { media: Media::None, still: None }));
                return;
            };
            let media = match pixels {
                Some((bytes, w, h, stride, alpha)) => {
                    let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                    Media::Still(gdk::MemoryTexture::new(w, h, format, &bytes, stride).into())
                }
                None => Media::None,
            };
            let still = picture.zip(mono).map(|(picture, mono)| {
                let mut batch = Batch::default();
                for (i, (level, key)) in picture.cells.iter().enumerate() {
                    if *level != 0 {
                        batch.put(&mono, (i % picture.cols) as i32, (i / picture.cols) as i32, RAMP[*level as usize], *key);
                    }
                }
                let node = gsk::ContainerNode::new(&batch.nodes(&mono)).upcast();
                (picture, node)
            });
            imp.loaded.borrow_mut().insert(idx, Rc::new(Loaded { media, still }));
            scene.queue_draw();
        });
    }

    /// Starts the change to slide `idx`, which is loaded.
    fn go(&self, idx: usize) {
        let imp = self.imp();
        imp.prev.set(imp.cur.replace(idx));
        imp.change.set(0.0);
        // Its time starts when it comes into sight.
        imp.shown.set(-self.unseen(imp.prev.get(), idx).1);
        imp.live.take();
        imp.live_nodes.take();
        self.fly();
    }

    fn has_apple(&self, idx: usize) -> bool {
        let spec = self.imp().spec.borrow();
        spec.slides.get(idx).is_some_and(|slide| slide.apple.unwrap_or(spec.apple))
    }

    /// Whether slide `cur` comes after `prev` through the apple.
    fn through(&self, prev: usize, cur: usize) -> bool {
        self.has_apple(prev) && self.imp().spec.borrow().slides.get(cur).is_some_and(|slide| slide.through)
    }

    /// The part of the change from `prev` to `cur`, seconds into it, through
    /// which no slide is seen: the dark with the apple alone in it, or the
    /// apple itself over the whole screen.
    fn unseen(&self, prev: usize, cur: usize) -> (f32, f32) {
        if self.through(prev, cur) { (CHANGE * 0.45, CHANGE * 0.55) } else { (DARK, CHANGE - DARK) }
    }

    /// Seconds into the change now, counted on from the last step; negative
    /// when none runs.
    fn change_now(&self) -> f32 {
        let imp = self.imp();
        let change = imp.change.get();
        if change < 0.0 {
            return change;
        }
        let since = imp.stepped.get().map_or(0.0, |at| at.elapsed().as_secs_f32().min(2.0 / FPS as f32));
        (change + since).min(CHANGE)
    }

    /// How dark the slide is, 0…1: it goes dark as a change begins and comes
    /// out of the dark as it ends. Not at all when the change is through the apple.
    fn dark(&self, change: f32) -> f32 {
        let imp = self.imp();
        if change < 0.0 || self.through(imp.prev.get(), imp.cur.get()) {
            return 0.0;
        }
        smooth(change / DARK).min(smooth((CHANGE - change) / DARK))
    }

    /// How much the apple shines by itself, 0…1. Over a slide it is characters
    /// on black; alone in the dark, and as it grows over the screen, its body
    /// is red and its glow wide.
    fn lit(&self, change: f32) -> f32 {
        let imp = self.imp();
        let (prev, cur) = (imp.prev.get(), imp.cur.get());
        if change >= 0.0 && self.through(prev, cur) {
            let (hide, show) = self.unseen(prev, cur);
            return if change < show { smooth(change / hide) } else { 0.0 };
        }
        self.dark(change)
    }

    /// When the change is through the apple: its red over everything, 0…1, and
    /// how much the slide under it is tinted by it.
    fn red(&self, change: f32) -> (f32, f32) {
        let imp = self.imp();
        let (prev, cur) = (imp.prev.get(), imp.cur.get());
        if change < 0.0 || !self.through(prev, cur) {
            return (0.0, 0.0);
        }
        let (hide, show) = self.unseen(prev, cur);
        if change < hide {
            (smooth((change / hide - 0.72) / 0.28), 0.0)
        } else if change < show {
            (1.0, 1.0)
        } else {
            let q = (change - show) / (CHANGE - show);
            (1.0 - smooth(q / 0.3), 1.0 - smooth(q))
        }
    }

    /// Where the apple rests over slide `idx`, on the screen's grid of
    /// characters; None when the slide has no apple.
    fn rest(&self, idx: usize, mono: &Mono, w: f32, h: f32) -> Option<Pose> {
        let spec = self.imp().spec.borrow();
        let slide = spec.slides.get(idx).filter(|slide| slide.apple.unwrap_or(spec.apple))?;
        let size = (h * APPLE_SIZE.0).min(w * APPLE_SIZE.1) * slide.apple_size;
        let (cols, rows) = ((size / mono.cw) as usize, (size / mono.ch) as usize);
        let (gw, gh) = (cols as f32 * mono.cw, rows as f32 * mono.ch);
        let x = ((w * slide.apple_at[0] - gw / 2.0) / mono.cw).round() * mono.cw;
        let y = ((h * slide.apple_at[1] - gh / 2.0) / mono.ch).round() * mono.ch;
        Some(Pose { x: x + gw / 2.0, y: y + gh / 2.0, size: gw, roll: 0.0, grid: (cols, rows) })
    }

    /// Where the apple is `change` seconds into a change (or at rest, when
    /// that is negative); None when it is not on screen.
    fn pose(&self, mono: &Mono, change: f32, w: f32, h: f32) -> Option<Pose> {
        let imp = self.imp();
        let (prev, cur) = (imp.prev.get(), imp.cur.get());
        if change < 0.0 {
            return self.rest(cur, mono, w, h);
        }
        let (from, to) = (self.rest(prev, mono, w, h), self.rest(cur, mono, w, h));
        // Dropped in from above the screen: it slows into its place, still rolling.
        let dropped = |to: Pose, p: f32| {
            let q = 1.0 - (1.0 - p).powi(3);
            Pose { y: -to.size + (to.y + to.size) * q, roll: -300.0 * (1.0 - q), ..to }
        };
        if self.through(prev, cur) {
            let (hide, show) = self.unseen(prev, cur);
            if change >= show {
                return to.map(|to| dropped(to, smooth((change - show) / (CHANGE - show))));
            }
            // It comes at the viewer until nothing but it is left.
            let from = from?;
            let q = (change / hide).min(1.0);
            let cover = 1.7 * (w * w + h * h).sqrt();
            return Some(Pose {
                x: from.x + (w / 2.0 - from.x) * smooth(q),
                y: from.y + (h / 2.0 - from.y) * smooth(q),
                size: from.size * (cover / from.size).powf(q * q * q),
                ..from
            });
        }
        // It sets off as the slide goes dark and lands as the next comes out.
        let p = smooth((change - DARK * 0.6) / (CHANGE - DARK * 1.2));
        match (from, to) {
            (Some(a), Some(b)) => {
                let far = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
                Some(Pose {
                    x: a.x + (b.x - a.x) * p,
                    // Tossed: the further it has to go, the higher.
                    y: a.y + (b.y - a.y) * p - (0.05 * h + 0.25 * far).min(0.22 * h) * (PI * p).sin(),
                    size: a.size + (b.size - a.size) * p,
                    roll: (if b.x < a.x { -360.0 } else { 360.0 }) * p % 360.0,
                    grid: b.grid,
                })
            }
            // It falls away, faster and faster.
            (Some(a), None) => (p < 1.0).then_some(Pose { y: a.y + (h + a.size - a.y) * p * p, roll: 240.0 * p, ..a }),
            (None, Some(b)) => Some(dropped(b, p)),
            (None, None) => None,
        }
    }

    /// The clip that should be running now: the old slide's until it is out of
    /// sight, none while no slide is seen, the new slide's after.
    fn running(&self) -> Option<gtk::MediaFile> {
        let imp = self.imp();
        let (prev, cur, change) = (imp.prev.get(), imp.cur.get(), imp.change.get());
        if change < 0.0 {
            return self.clip(cur);
        }
        let (hide, show) = self.unseen(prev, cur);
        if change < hide {
            self.clip(prev)
        } else if change < show {
            None
        } else {
            self.clip(cur)
        }
    }

    /// While only the apple is seen, it is drawn at the screen's own pace: it
    /// is all that moves, and alone it is cheap to draw.
    fn fly(&self) {
        let imp = self.imp();
        if imp.change.get() < 0.0 || imp.tick.borrow().is_none() || imp.flight.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|scene, _| {
            let imp = scene.imp();
            let change = imp.change.get();
            if change < 0.0 || imp.tick.borrow().is_none() {
                imp.flight.take();
                return glib::ControlFlow::Break;
            }
            if scene.dark(change) >= 1.0 || scene.through(imp.prev.get(), imp.cur.get()) {
                scene.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        imp.flight.replace(Some(id));
    }

    /// Moves or stands still: the timer runs and the clip plays unless a
    /// fullscreen window hides the desktop.
    fn set_active(&self, active: bool) {
        let imp = self.imp();
        if active == imp.tick.borrow().is_some() {
            return;
        }
        if let Some(id) = imp.tick.take() {
            id.remove();
        } else {
            let weak = self.downgrade();
            let last = Cell::new(Instant::now());
            let id = glib::timeout_add_local(Duration::from_secs_f64(1.0 / f64::from(FPS)), move || {
                let Some(scene) = weak.upgrade() else { return glib::ControlFlow::Break };
                let now = Instant::now();
                scene.step(now.duration_since(last.replace(now)).as_secs_f32().min(0.1));
                // Two ticks fit between two frames of a clip; a third without
                // one, and there is a picture, or a clip that has stopped.
                let quiet = scene.imp().quiet.get().saturating_add(1);
                scene.imp().quiet.set(quiet);
                if quiet >= 3 {
                    scene.queue_draw();
                }
                glib::ControlFlow::Continue
            });
            imp.tick.replace(Some(id));
        }
        if active {
            if let Some(media) = self.running() {
                media.play();
            }
            self.fly();
        } else {
            for media in imp.players.borrow().values() {
                media.pause();
            }
        }
    }

    /// Asks for slide `idx` (any number wraps around); it comes once loaded.
    fn show(&self, idx: i64) {
        let n = self.imp().spec.borrow().slides.len() as i64;
        if n > 0 {
            self.imp().want.set(Some(idx.rem_euclid(n) as usize));
        }
    }

    fn step(&self, dt: f32) {
        let imp = self.imp();
        let spec = imp.spec.borrow().clone();
        let t = imp.time.get() + dt;
        imp.time.set(t);
        imp.stepped.set(Some(Instant::now()));
        let ((x, y), (ax, ay)) = (imp.look.get(), imp.aim.get());
        let k = 1.0 - (-dt * 4.0).exp();
        imp.look.set((x + (ax - x) * k, y + (ay - y) * k));

        let n = spec.slides.len();
        if n == 0 {
            return;
        }
        imp.shown.set(imp.shown.get() + dt);
        if imp.loaded.borrow().contains_key(&imp.cur.get()) {
            imp.age.set(imp.age.get() + dt);
        }
        let change = imp.change.get();
        if change >= 0.0 {
            let (prev, cur) = (imp.prev.get(), imp.cur.get());
            let (hide, show) = self.unseen(prev, cur);
            let passes = |at: f32| change < at && change + dt >= at;
            // Nothing of a clip is lost while no slide is seen: it waits there.
            if passes(hide)
                && let Some(media) = self.clip(prev)
            {
                media.pause();
            }
            // The new slide's clip is put where the slide starts, unless it is
            // the old slide's clip and has arrived at this very place.
            if passes(CHANGE / 2.0)
                && let Some(media) = self.clip(cur)
            {
                let from = spec.slides.get(cur).map_or(0.0, |slide| slide.from);
                if media.is_ended() || (media.timestamp() as f32 / 1e6 - from).abs() > 0.3 {
                    media.seek((f64::from(from) * 1e6) as i64);
                }
            }
            if passes(show)
                && imp.tick.borrow().is_some()
                && let Some(media) = self.clip(cur)
            {
                media.play();
            }
            if change + dt < CHANGE {
                imp.change.set(change + dt);
            } else {
                imp.change.set(-1.0);
                // Only the slide on screen stays in memory; a clip left behind stops.
                let cur = imp.cur.get();
                let playing = self.clip(cur);
                imp.loaded.borrow_mut().retain(|idx, loaded| {
                    if *idx != cur
                        && let Media::Clip(media) = &loaded.media
                        && playing.as_ref() != Some(media)
                    {
                        media.pause();
                    }
                    *idx == cur
                });
                imp.players.borrow_mut().retain(|_, media| playing.as_ref() == Some(media));
            }
        } else {
            let cur = imp.cur.get();
            // Where the slide is: a clip by its own clock.
            let (clip, span, length) = (self.clip(cur), self.span(cur), self.length(cur));
            let at = match (&clip, span) {
                (Some(media), Some((from, _))) => media.timestamp() as f32 / 1e6 - from,
                _ => imp.shown.get(),
            };
            let ended = clip.as_ref().is_some_and(|media| media.is_ended());
            // A clip opened anew (another size, a scene that stood still) is at
            // its own start, not at this slide's.
            if at < -0.3
                && let (Some(media), Some((from, _))) = (&clip, span)
                && !media.is_seeking()
            {
                media.seek((f64::from(from) * 1e6) as i64);
            }
            if n > 1 && !imp.held.get() {
                if imp.want.get().is_none() {
                    if at > length * 0.5 {
                        self.load((cur + 1) % n);
                    }
                    // The old slide is seen, and its clip runs, until it has
                    // gone out of sight.
                    if ended || at >= length - self.unseen(cur, (cur + 1) % n).0 {
                        imp.want.set(Some((cur + 1) % n));
                    }
                }
            } else if (ended || at >= length)
                && let (Some(media), Some((from, _))) = (&clip, span)
            {
                // Held, or the only one: it goes round.
                media.seek((f64::from(from) * 1e6) as i64);
                media.play();
            }
            if let Some(next) = imp.want.get() {
                if next == cur {
                    imp.want.set(None);
                } else if imp.loaded.borrow().contains_key(&next) {
                    imp.want.set(None);
                    self.go(next);
                } else {
                    self.load(next);
                }
            }
        }
        // The rest is only for eyes: a hidden scene is not drawn and waits.
        if t - imp.drawn.get() > 0.5 {
            return;
        }
        let (w, h) = (self.width() as f32, self.height() as f32);
        for f in imp.feathers.borrow_mut().iter_mut() {
            f.y += f.speed * dt;
            if f.y > h + f.size {
                f.y = -f.size;
                f.x = (f.x + w * 0.618) % w.max(1.0);
            }
        }
        if t >= imp.next_burst.get() {
            imp.burst.set((t, 0.16 + glib::random_double() as f32 * 0.22, 0.2 + glib::random_double() as f32 * 0.3));
            imp.next_burst.set(t + 14.0 + glib::random_double() as f32 * 30.0);
        }
        let glitch = self.glitch();
        // The apple turns once in about eleven seconds, faster through a glitch
        // and in flight.
        let change = imp.change.get();
        let flight = if change >= 0.0 { (PI * change / CHANGE).sin() } else { 0.0 };
        imp.yaw.set((imp.yaw.get() + dt * (0.55 + 6.0 * glitch + 3.5 * flight)) % TAU);
        let Some(mono) = self.mono() else { return };
        let visible = self.visible_slide();
        let Some(slide) = spec.slides.get(visible) else { return };
        // The apple is drawn as it will rest: over the new slide from the start
        // of a change, unless it only leaves the old one or grows out of it.
        let (prev, cur) = (imp.prev.get(), imp.cur.get());
        let leaves = !self.has_apple(cur) || (self.through(prev, cur) && visible == prev);
        let whose = if change >= 0.0 && leaves { prev } else { cur };
        if t >= imp.apple_due.get()
            && let Some(rest) = self.rest(whose, &mono, w, h)
        {
            imp.apple_due.set(t + 1.0 / APPLE_HZ);
            let (lx, ly) = imp.look.get();
            // A slight lean: more, and the stem hides behind the apple's top.
            let lean = (lx.clamp(-1.0, 1.0) * 0.35, ly.clamp(-1.0, 1.0) * 0.12);
            let bitten = spec.slides.get(whose).is_some_and(|slide| slide.bitten);
            imp.apple.borrow_mut().render(rest.grid.0, rest.grid.1, mono.ch / mono.cw, imp.yaw.get(), lean, bitten);
            imp.apple_node.take();
        }
        // A clip in characters: its frame is drawn small and read back, as often
        // as the apple turns.
        let loaded = imp.loaded.borrow().get(&visible).cloned();
        if let Some(loaded) = loaded
            && matches!(loaded.media, Media::Clip(_))
            && self.characters(visible) > 0.0
            && (t >= imp.live_due.get() || imp.live.borrow().is_none())
        {
            imp.live_due.set(t + 1.0 / APPLE_HZ);
            let picture = self.read_frame(&mono, &loaded, slide.focus);
            if picture.is_some() {
                imp.live.replace(picture);
                imp.live_nodes.take();
            }
        }
    }

    /// The slide's picture or clip over `w` x `h`: as large as covers it and no
    /// larger, on whole pixels, so a clip of the screen's width is not resampled.
    fn pixels(&self, snapshot: &gtk::Snapshot, loaded: &Loaded, focus: f32, w: f32, h: f32) {
        match &loaded.media {
            Media::None => {}
            Media::Still(texture) => snapshot.append_texture(texture, &graphene::Rect::new(0.0, 0.0, w, h)),
            Media::Clip(media) => {
                let (dw, dh) = cover(media.intrinsic_aspect_ratio() as f32, w, h);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(
                    (-(dw - w) / 2.0).round(),
                    (-(dh - h) * focus.clamp(0.0, 1.0)).round(),
                ));
                media.snapshot(snapshot, f64::from(dw), f64::from(dh));
                snapshot.restore();
            }
        }
    }

    /// The clip's current frame as characters.
    fn read_frame(&self, mono: &Mono, loaded: &Loaded, focus: f32) -> Option<Picture> {
        let imp = self.imp();
        let (w, h) = imp.size.get();
        let grid = self.grid(mono);
        let (gw, gh) = (grid.0 * SAMPLES.0, grid.1 * SAMPLES.1);
        let small = gtk::Snapshot::new();
        small.scale(SAMPLES.0 as f32 / mono.cw, SAMPLES.1 as f32 / mono.ch);
        // The frame's own texture, as `pixels` places it: through the clip's
        // paintable the same drawing costs the CPU six times as much.
        let frame = match &loaded.media {
            Media::Clip(media) => media.current_image().downcast::<gdk::Texture>().ok(),
            _ => None,
        };
        match frame {
            Some(texture) => {
                let (w, h) = (w as f32, h as f32);
                let (dw, dh) = cover(texture.width() as f32 / texture.height() as f32, w, h);
                small.translate(&graphene::Point::new((-(dw - w) / 2.0).round(), (-(dh - h) * focus.clamp(0.0, 1.0)).round()));
                small.append_scaled_texture(&texture, gsk::ScalingFilter::Trilinear, &graphene::Rect::new(0.0, 0.0, dw, dh));
            }
            None => self.pixels(&small, loaded, focus, w as f32, h as f32),
        }
        let node = small.to_node()?;
        let renderer = self.native()?.renderer()?;
        let texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, gw as f32, gh as f32)));
        // In the renderer's own order of bytes: nothing is turned around.
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
        let (frame, stride) = downloader.download_bytes();
        Some(glyphs::picture(&frame, stride, 4, false, grid.0, grid.1, 3))
    }

    /// Everything of slide `idx`, opaque: the slide and the feathers, the dark
    /// over them through a change, and the apple.
    fn draw(&self, snapshot: &gtk::Snapshot, idx: usize, w: f32, h: f32) {
        let imp = self.imp();
        let spec = imp.spec.borrow().clone();
        let Some(slide) = spec.slides.get(idx) else { return };
        let Some(loaded) = imp.loaded.borrow().get(&idx).cloned() else { return };
        let (t, look) = (imp.time.get(), imp.look.get());
        let mono = self.mono();
        // Nothing to show (a clip that failed): the slide stays clear and the
        // style's wallpaper is seen under the feathers and the apple.
        let empty = match &loaded.media {
            Media::None => loaded.still.is_none(),
            Media::Clip(media) => media.error().is_some(),
            Media::Still(_) => false,
        };
        let part = if mono.is_some() && !empty { self.characters(idx) } else { 0.0 };
        let edge = part * w;
        let change = self.change_now();
        let (dark, (red, tint)) = (self.dark(change), self.red(change));
        let all = graphene::Rect::new(-200.0, 0.0, w + 400.0, h);
        // In the dark, and under the apple's red, there is no slide to draw.
        let seen = dark < 1.0 && red < 1.0;
        if seen && tint > 0.0 {
            snapshot.push_blend(gsk::BlendMode::Multiply);
        }
        if seen && !empty {
            snapshot.append_color(&gdk::RGBA::BLACK, &all);
        }
        if seen && part < 1.0 && !empty {
            snapshot.push_clip(&graphene::Rect::new(edge, 0.0, w - edge, h));
            self.pixels(snapshot, &loaded, slide.focus, w, h);
            snapshot.pop();
        }
        if let Some(mono) = &mono
            && seen
            && part > 0.0
        {
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, edge, h));
            let since = if idx == imp.cur.get() && !slide.sweep { imp.shown.get() } else { REVEAL };
            self.write(snapshot, mono, &loaded, since, t);
            snapshot.pop();
            if part < 1.0 {
                // The line that rewrites the picture, and its glow on what is written.
                let glow = [
                    gsk::ColorStop::new(0.0, gdk::RGBA::new(1.0, 0.1, 0.12, 0.0)),
                    gsk::ColorStop::new(1.0, gdk::RGBA::new(1.0, 0.1, 0.12, 0.45)),
                ];
                snapshot.append_linear_gradient(
                    &graphene::Rect::new(edge - 90.0, 0.0, 90.0, h),
                    &graphene::Point::new(edge - 90.0, 0.0),
                    &graphene::Point::new(edge, 0.0),
                    &glow,
                );
                snapshot.append_color(&gdk::RGBA::WHITE, &graphene::Rect::new(edge - 1.0, 0.0, 2.5, h));
            }
        }
        if spec.feathers && seen {
            self.feathers(snapshot, t, look);
        }
        if seen && tint > 0.0 {
            // Seen through the apple: what is white is its red.
            snapshot.pop();
            let k = 1.0 - tint;
            let glass = gdk::RGBA::new(RED.0 + (1.0 - RED.0) * k, RED.1 + (1.0 - RED.1) * k, RED.2 + (1.0 - RED.2) * k, 1.0);
            snapshot.append_color(&glass, &all);
            snapshot.pop();
        }
        if dark > 0.0 {
            snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, dark), &all);
        }
        if let Some(mono) = &mono
            && let Some(pose) = self.pose(mono, change, w, h)
        {
            self.apple(snapshot, mono, &pose, self.lit(change), t, look);
        }
        if red > 0.0 {
            snapshot.append_color(&gdk::RGBA::new(RED.0, RED.1, RED.2, red), &all);
        }
    }

    /// The slide in characters: a still writes itself out from the left, then
    /// stays as one node with a few characters flickering and a band of light
    /// passing down; a clip is written anew for every frame.
    fn write(&self, snapshot: &gtk::Snapshot, mono: &Mono, loaded: &Loaded, since: f32, t: f32) {
        let imp = self.imp();
        let live = imp.live.borrow();
        let (picture, node) = match (&loaded.still, &*live) {
            (Some((picture, node)), _) => (picture, Some(node)),
            (None, Some(picture)) => (picture, None),
            _ => return,
        };
        let (cols, rows) = (picture.cols, picture.rows);
        let progress = (since / REVEAL).clamp(0.0, 1.0);
        match node {
            Some(node) if progress >= 1.0 => snapshot.append_node(node),
            None if progress >= 1.0 => {
                let mut kept = imp.live_nodes.borrow_mut();
                let nodes = kept.get_or_insert_with(|| {
                    // One mask for the whole screen of characters: the renderer
                    // then draws a texture, not forty thousand glyphs a frame.
                    let native = self.native();
                    let scale = native.as_ref().and_then(|n| n.surface()).map_or(1.0, |s| s.scale() as f32);
                    let mut atlas = imp.atlas.borrow_mut();
                    if !atlas.as_ref().is_some_and(|a| a.fits(mono, scale)) {
                        *atlas = native.as_ref().and_then(|n| n.renderer()).and_then(|r| Atlas::new(mono, &r, scale));
                    }
                    if let Some(atlas) = atlas.as_ref() {
                        let (w, h) = imp.size.get();
                        let size = ((w as f32 * scale).ceil() as usize, (h as f32 * scale).ceil() as usize);
                        return vec![atlas.node(mono, picture, size)];
                    }
                    let mut batch = Batch::default();
                    for (i, (level, key)) in picture.cells.iter().enumerate() {
                        if *level != 0 {
                            batch.put(mono, (i % cols) as i32, (i / cols) as i32, RAMP[*level as usize], *key);
                        }
                    }
                    batch.nodes(mono)
                });
                for node in nodes.iter() {
                    snapshot.append_node(node);
                }
            }
            _ => {
                let mut batch = Batch::default();
                let white = glyphs::rgba(1.0, 0.92, 0.9, 1.0);
                for (i, (level, key)) in picture.cells.iter().enumerate() {
                    if *level == 0 {
                        continue;
                    }
                    let (col, row) = (i % cols, i / cols);
                    if progress < 1.0 {
                        let due = 0.8 * col as f32 / cols as f32 + 0.2 * noise(col as u32, row as u32);
                        if due > progress {
                            continue;
                        }
                        // The freshest characters are still being chosen.
                        if progress - due < 0.04 {
                            let any = 33 + (noise(i as u32, (t * 30.0) as u32) * 93.0) as u8;
                            batch.put(mono, col as i32, row as i32, any, white);
                            continue;
                        }
                    }
                    batch.put(mono, col as i32, row as i32, RAMP[*level as usize], *key);
                }
                batch.draw(mono, snapshot);
            }
        }
        if node.is_none() || progress < 1.0 || cols == 0 {
            return;
        }
        // A still lives a little: some characters change, ten times a second.
        let mut over = Batch::default();
        let tick = (t * 10.0) as u32;
        for k in 0..(picture.cells.len() / 700) as u32 {
            let i = (noise(k, tick) * (picture.cells.len() - 1) as f32) as usize;
            let (level, key) = picture.cells[i];
            if level == 0 {
                continue;
            }
            let (col, row) = (i % cols, i / cols);
            snapshot.append_color(
                &gdk::RGBA::BLACK,
                &graphene::Rect::new(col as f32 * mono.cw, row as f32 * mono.ch, mono.cw, mono.ch),
            );
            over.put(mono, col as i32, row as i32, 33 + (noise(k + 7, tick) * 93.0) as u8, key);
        }
        // The band of light: three rows written again in white.
        let band = ((t * 0.09).fract() * (rows as f32 + 12.0)) as i32 - 6;
        for (dr, alpha) in [(-1, 0.22), (0, 0.5), (1, 0.22)] {
            let row = band + dr;
            if row < 0 || row >= rows as i32 {
                continue;
            }
            let key = glyphs::rgba(1.0, 1.0, 1.0, alpha);
            for col in 0..cols {
                let (level, _) = picture.cells[row as usize * cols + col];
                if level != 0 {
                    over.put(mono, col as i32, row, RAMP[level as usize], key);
                }
            }
        }
        if !over.is_empty() {
            over.draw(mono, snapshot);
        }
    }

    fn feathers(&self, snapshot: &gtk::Snapshot, t: f32, look: (f32, f32)) {
        let imp = self.imp();
        let [vane, shaft] = imp.feather.get_or_init(|| {
            let vane = gsk::PathBuilder::new();
            vane.move_to(-0.5, 0.0);
            vane.cubic_to(-0.25, -0.20, 0.25, -0.17, 0.5, 0.0);
            vane.cubic_to(0.22, 0.13, -0.22, 0.15, -0.5, 0.0);
            vane.close();
            let shaft = gsk::PathBuilder::new();
            shaft.move_to(-0.66, 0.014);
            shaft.line_to(0.46, 0.0);
            shaft.line_to(-0.66, -0.014);
            shaft.close();
            [vane.to_path(), shaft.to_path()]
        });
        for f in imp.feathers.borrow().iter() {
            let swing = (t * 0.5 + f.phase).sin();
            // The near feathers slide further against the pointer.
            let x = f.x + f.sway * swing - look.0 * (8.0 + 30.0 * f.depth);
            let y = f.y - look.1 * (5.0 + 18.0 * f.depth);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, y));
            snapshot.rotate(70.0 + 38.0 * (t * 0.5 + f.phase + 1.2).sin());
            snapshot.scale(f.size, f.size);
            let alpha = 0.55 + 0.4 * f.depth;
            snapshot.append_fill(vane, gsk::FillRule::Winding, &gdk::RGBA::new(0.02, 0.02, 0.03, alpha));
            // A sheen along the upper barbs, so a black feather shows on black.
            snapshot.save();
            snapshot.translate(&graphene::Point::new(0.0, -0.035));
            snapshot.scale(0.92, 0.5);
            snapshot.append_fill(vane, gsk::FillRule::Winding, &gdk::RGBA::new(0.34, 0.34, 0.42, 0.34 * alpha));
            snapshot.restore();
            snapshot.append_fill(shaft, gsk::FillRule::Winding, &gdk::RGBA::new(0.5, 0.5, 0.56, 0.6 * alpha));
            snapshot.restore();
        }
    }

    /// The apple at `pose`: a red glow, its shape in black so that nothing
    /// shows through (in red, as far as it is `lit`), and its characters.
    fn apple(&self, snapshot: &gtk::Snapshot, mono: &Mono, pose: &Pose, lit: f32, t: f32, look: (f32, f32)) {
        let apple = self.imp().apple.borrow();
        let (cols, rows) = apple.grid;
        if apple.cells.is_empty() || cols == 0 {
            return;
        }
        let (gw, gh) = (cols as f32 * mono.cw, rows as f32 * mono.ch);
        // Nudged with the pointer: it is nearer than the slide.
        let center = graphene::Point::new(pose.x + look.0 * 9.0, pose.y + look.1 * 6.0);
        let radius = pose.size * (0.62 + 0.2 * lit);
        let pulse = (0.85 + 0.15 * (t * 1.1).sin()) * (1.0 + 1.6 * lit);
        let glow = [
            gsk::ColorStop::new(0.0, gdk::RGBA::new(0.9, 0.04, 0.08, 0.34 * pulse)),
            gsk::ColorStop::new(0.55, gdk::RGBA::new(0.9, 0.04, 0.08, 0.16 * pulse)),
            gsk::ColorStop::new(1.0, gdk::RGBA::new(0.9, 0.04, 0.08, 0.0)),
        ];
        let around = graphene::Rect::new(center.x() - radius, center.y() - radius, 2.0 * radius, 2.0 * radius);
        snapshot.append_radial_gradient(&around, &center, radius, radius, 0.0, 1.0, &glow);
        snapshot.save();
        snapshot.translate(&center);
        // At rest it sits on the screen's grid as it was drawn; in flight it
        // rolls, and is as large as the way between two places asks.
        if pose.roll.abs() > 0.01 {
            snapshot.rotate(pose.roll);
        }
        let k = pose.size / gw;
        if (k - 1.0).abs() > 0.001 {
            snapshot.scale(k, k);
        }
        snapshot.translate(&graphene::Point::new(-gw / 2.0, -gh / 2.0));
        let lit_key = (lit.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut cached = self.imp().apple_node.borrow_mut();
        if cached.as_ref().is_none_or(|(k, _)| *k != lit_key) {
            let local = gtk::Snapshot::new();
            let mut batch = Batch::default();
            let mut run: Option<(u16, u16, u16)> = None;
            let black = gdk::RGBA::new(0.36 * lit, 0.0, 0.04 * lit, 0.94);
            let flush = |run: Option<(u16, u16, u16)>| {
                if let Some((row, from, to)) = run {
                    local.append_color(
                        &black,
                        &graphene::Rect::new(
                            f32::from(from) * mono.cw - 1.0,
                            f32::from(row) * mono.ch,
                            f32::from(to - from + 1) * mono.cw + 2.0,
                            mono.ch,
                        ),
                    );
                }
            };
            for cell in &apple.cells {
                run = match run {
                    Some((row, from, to)) if row == cell.row && cell.col == to + 1 => Some((row, from, cell.col)),
                    other => {
                        flush(other);
                        Some((cell.row, cell.col, cell.col))
                    }
                };
                batch.put(
                    mono,
                    i32::from(cell.col),
                    i32::from(cell.row),
                    RAMP[cell.level as usize],
                    apple_color(cell.material, cell.shade),
                );
            }
            flush(run);
            batch.draw(mono, &local);
            *cached = local.to_node().map(|n| (lit_key, n));
        }
        if let Some((_, node)) = cached.as_ref() {
            snapshot.append_node(node);
        }
        snapshot.restore();
    }
}

/// How long the scene's process outlives the last seen desktop: a glance at
/// another workspace does not restart it, a game gets its memory back.
const REST: Duration = Duration::from_secs(20);

/// The socket the scene's process `pid` answers on, next to the shell's own.
fn socket(pid: &str) -> Result<PathBuf, String> {
    let shell = crate::msg::socket_path()?;
    let stem = shell.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(shell.with_file_name(format!("{stem}-scene-{pid}.sock")))
}

/// A muted, short-lived view inside the chooser. No second layer, IPC endpoint
/// or process restart on a failed clip.
pub(super) fn preview(spec: &style::Scene) -> gtk::Widget {
    let scene = Scene::new(spec);
    scene.connect_map(|s| s.set_active(true));
    scene.connect_unmap(|s| {
        s.set_active(false);
        let imp = s.imp();
        for media in imp.players.borrow().values() {
            media.clear();
        }
        imp.players.borrow_mut().clear();
        imp.loaded.borrow_mut().clear();
        imp.live.take();
        imp.live_nodes.take();
        imp.atlas.take();
        imp.apple_node.take();
        crate::util::trim_heap();
    });
    scene.upcast()
}

/// The shell's half. The scene itself runs in a process of its own (`yamato
/// scene-host <style>`, see `host`): clips are decoded and a screen of textures
/// is kept there, and a renderer that dies for want of video memory takes the
/// wallpaper down, not the bar. The shell starts it while the style has a
/// scene and a desktop is seen, and starts it again when it fails.
struct Keeper {
    shell: Shell,
    child: RefCell<Option<Child>>,
    enabled: Cell<bool>,
    /// Since when fullscreen windows have hidden every desktop.
    hidden: Cell<Option<Instant>>,
    /// Failures in a row, and when the next start may be tried.
    failures: Cell<u32>,
    retry: Cell<Option<Instant>>,
    /// Game mode is on: everything is the game's, the wallpaper stands still.
    game: Cell<bool>,
    /// The card could not decode the clips: the CPU does, until the scene
    /// next rests (a game that filled the card's memory has likely ended).
    software: Cell<bool>,
}

struct Child {
    process: gio::Subprocess,
    /// The style it shows.
    style: String,
    /// Where it answers; kept, for a process that has ended has no pid to ask.
    socket: Option<PathBuf>,
}

impl Keeper {
    fn later(self: &Rc<Self>, after: Duration) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(after, move || {
            if let Some(keeper) = weak.upgrade() {
                keeper.sync();
            }
        });
    }

    /// Starts or stops the process to match the style, the windows and `enabled`.
    fn sync(self: &Rc<Self>) {
        let style = self.shell.style().current();
        // Window titles change frequently. Static styles never need a blocking
        // compositor round trip to check whether the scene should be paused.
        let meta = self.shell.style().meta();
        let requested = self.enabled.get() && meta.live() && meta.scene.is_some();
        self.game.set(requested && crate::anim::is_game_mode());
        let has = requested && !self.game.get();
        let seen = has && covered(self.shell.niri(), &self.shell.monitors()).contains(&false);
        if seen || !has {
            self.hidden.set(None);
        } else if self.hidden.get().is_none() {
            self.hidden.set(Some(Instant::now()));
            self.later(REST + Duration::from_millis(100));
        }
        let rested = self.hidden.get().is_some_and(|since| since.elapsed() >= REST);
        let stale = self.child.borrow().as_ref().is_some_and(|child| child.style != style);
        if !has || stale || rested {
            self.stop();
        }
        if rested {
            self.software.set(false);
        }
        if seen && self.child.borrow().is_none() {
            match self.retry.get().map(|at| at.saturating_duration_since(Instant::now())) {
                Some(wait) if !wait.is_zero() => self.later(wait + Duration::from_millis(50)),
                _ => self.start(&style),
            }
        }
    }

    /// Counts a failure and puts the next start off: 4, 8, … 60 seconds.
    fn put_off(self: &Rc<Self>, failures: u32) -> u64 {
        self.failures.set(failures);
        let wait = Duration::from_secs((2u64 << failures.min(5)).min(60));
        self.retry.set(Some(Instant::now() + wait));
        self.later(wait + Duration::from_millis(50));
        wait.as_secs()
    }

    fn start(self: &Rc<Self>, style: &str) {
        // A rebuilt binary leaves the running one's path "… (deleted)".
        let path = std::env::current_exe().unwrap_or_default();
        let exe = if path.is_file() {
            path
        } else {
            let named = PathBuf::from(path.to_string_lossy().trim_end_matches(" (deleted)"));
            if named.is_file() { named } else { PathBuf::from("yamato") }
        };
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDIN_PIPE);
        if self.software.get() {
            launcher.setenv(DECODE, "software", true);
        }
        let argv = [exe.as_os_str(), std::ffi::OsStr::new("scene-host"), std::ffi::OsStr::new(style)];
        let process = match launcher.spawn(&argv) {
            Ok(process) => process,
            Err(e) => {
                let wait = self.put_off(self.failures.get() + 1);
                log::warn!("scene: {}: {e}, again in {wait} s", exe.display());
                return;
            }
        };
        let (weak, mine, started) = (Rc::downgrade(self), process.clone(), Instant::now());
        glib::spawn_future_local(async move {
            let _ = mine.wait_future().await;
            let Some(keeper) = weak.upgrade() else { return };
            // Stopped by the shell, it is no longer the one kept.
            if !keeper.child.borrow().as_ref().is_some_and(|kept| kept.process == mine) {
                return;
            }
            keeper.stop();
            if mine.has_exited() && mine.exit_status() == ON_CPU && !keeper.software.replace(true) {
                log::warn!("scene: the card could not decode the clip; again on the CPU");
                keeper.sync();
                return;
            }
            let wait =
                keeper.put_off(if started.elapsed() > Duration::from_secs(60) { 1 } else { keeper.failures.get() + 1 });
            let how = if mine.has_exited() {
                format!("status {}", mine.exit_status())
            } else {
                format!("signal {}", mine.term_sig())
            };
            log::warn!("scene: its process ended ({how}), again in {wait} s");
        });
        let socket = process.identifier().and_then(|pid| socket(&pid).ok());
        self.child.replace(Some(Child { process, style: style.to_owned(), socket }));
    }

    fn stop(&self) {
        if let Some(child) = self.child.take() {
            child.process.force_exit();
            if let Some(path) = child.socket {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn command(self: &Rc<Self>, args: &[String]) -> Result<String, String> {
        let on = match args.first().map(String::as_str) {
            Some("on") => true,
            Some("off") => false,
            Some("toggle") => !self.enabled.get(),
            _ => return self.ask(args),
        };
        self.enabled.set(on);
        if on && self.shell.style().meta().scene.is_some() && !self.shell.style().meta().live() {
            self.shell.style().remember(&self.shell.style().current(), None)?;
        }
        self.failures.set(0);
        self.retry.set(None);
        self.sync();
        Ok(if on { "on".into() } else { "off".into() })
    }

    /// Passes a request on to the scene's process, or says why there is none.
    fn ask(&self, args: &[String]) -> Result<String, String> {
        let socket = self.child.borrow().as_ref().and_then(|child| child.socket.clone());
        let Some(socket) = socket else {
            let why = if !self.enabled.get() {
                "off".to_owned()
            } else if self.shell.style().meta().scene.is_none() {
                "the style has no scene".to_owned()
            } else if !self.shell.style().meta().live() {
                "static wallpaper selected".to_owned()
            } else if self.game.get() {
                "off for game mode: the style's wallpaper is what is shown".to_owned()
            } else if self.hidden.get().is_some() {
                "resting: a fullscreen window hides the desktop".to_owned()
            } else if let Some(at) = self.retry.get() {
                format!("its process failed {} times, again in {} s", self.failures.get(), at.saturating_duration_since(Instant::now()).as_secs())
            } else {
                "starting".to_owned()
            };
            return if args.is_empty() { Ok(why) } else { Err(why) };
        };
        // Asked on the main loop: a scene busy opening its clip is not waited for.
        let reply = crate::msg::request_at(&socket, args, Duration::from_millis(500))
            .map_err(|_| "the scene is still starting".to_owned())?;
        if reply.ok { Ok(reply.msg) } else { Err(reply.msg) }
    }
}

pub fn init(shell: &Shell) {
    let keeper = Rc::new(Keeper {
        shell: shell.clone(),
        child: RefCell::default(),
        enabled: Cell::new(true),
        hidden: Cell::default(),
        failures: Cell::default(),
        retry: Cell::default(),
        game: Cell::default(),
        software: Cell::default(),
    });
    shell.provide(keeper.clone());
    let k = keeper.clone();
    on_windows(shell.niri(), move || k.sync());
    let k = keeper.clone();
    shell.style().connect_changed(move |_| {
        k.failures.set(0);
        k.retry.set(None);
        k.sync();
        // The style's hook reloads Hyprland, and that ends game mode.
        k.later(Duration::from_secs(1));
        glib::ControlFlow::Continue
    });
    let k = keeper.clone();
    shell.display().monitors().connect_items_changed(move |_, _, _, _| k.sync());
    let k = keeper.clone();
    shell.app().connect_shutdown(move |_| k.stop());
    shell.register_command(
        "scene",
        "[next|prev|N|hold|on|off|toggle]  the style's live wallpaper: another slide, stay on this one, or none",
        move |_, args| keeper.command(args),
    );
}

/// `yamato scene-frames DIR [COLS ROWS COUNT]`: the apple turning once, as
/// COUNT frames of COLS x ROWS characters in Pango markup, written to DIR as
/// 00.txt, 01.txt, …. A lock screen shows them in a label, one after another
/// (yamato-lock-info frames); the style keeps the files, made once.
pub fn frames(args: &[String]) -> Result<(), String> {
    let dir = std::path::Path::new(args.first().ok_or("usage: yamato scene-frames DIR [COLS ROWS COUNT]")?);
    let number = |i: usize, default: usize| match args.get(i) {
        Some(text) => text.parse::<usize>().ok().filter(|n| (1..=400).contains(n)).ok_or(format!("bad number `{text}`")),
        None => Ok(default),
    };
    let (cols, rows, count) = (number(1, 40)?, number(2, 20)?, number(3, 48)?);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut apple = Apple::default();
    for frame in 0..count {
        // A cell of a label's text: a line of a monospace font is 1.32 em
        // high in Pango and a character 0.6 em wide.
        apple.render(cols, rows, 2.2, TAU * frame as f32 / count as f32, (0.0, 0.0), false);
        let mut grid = vec![None; cols * rows];
        for cell in &apple.cells {
            let key = apple_color(cell.material, cell.shade) >> 8;
            grid[usize::from(cell.row) * cols + usize::from(cell.col)] = Some((RAMP[cell.level as usize] as char, key));
        }
        // Word joiners at both ends: hyprlock trims the spaces there.
        let mut text = String::from("\u{2060}");
        for row in grid.chunks(cols) {
            let mut open = None;
            for cell in row {
                let color = cell.map(|(_, color)| color);
                if color != open {
                    if open.is_some() {
                        text.push_str("</span>");
                    }
                    if let Some(color) = color {
                        text.push_str(&format!("<span foreground=\"#{color:06x}\">"));
                    }
                    open = color;
                }
                text.push(cell.map_or(' ', |(c, _)| c));
            }
            if open.is_some() {
                text.push_str("</span>");
            }
            text.push('\n');
        }
        text.pop();
        text.push('\u{2060}');
        let path = dir.join(format!("{frame:02}.txt"));
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Has the shell look again at whether the scene should run: game mode has
/// just been turned on or off.
pub fn refresh(shell: &Shell) {
    if let Some(keeper) = shell.get::<Keeper>() {
        keeper.later(Duration::from_millis(300));
    }
}

/// The scene's own process: a scene on every monitor for the style `style`,
/// until the shell that started it closes its end of stdin.
pub fn host(app: &gtk::Application, style: &str) -> Result<(), String> {
    let spec = style::scene_of(style)?.filter(|s| !s.slides.is_empty()).ok_or_else(|| format!("style `{style}` has no scene"))?;
    let display = gdk::Display::default().ok_or("no display")?;
    let css = gtk::CssProvider::new();
    css.load_from_string("window { background: none; }");
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    // Monitors may all go; the process stays for the next one.
    std::mem::forget(app.hold());
    let niri = Rc::new(Niri::new());
    let scenes: Rc<RefCell<Vec<(gtk::Window, Scene, gdk::Monitor)>>> = Rc::default();

    let rebuild = {
        let (app, display, niri, scenes) = (app.clone(), display.clone(), niri.clone(), scenes.clone());
        move || {
            for (window, scene, _) in scenes.take() {
                scene.set_active(false);
                window.destroy();
            }
            let mut made = Vec::new();
            let monitors: Vec<gdk::Monitor> = display.monitors().iter::<gdk::Monitor>().filter_map(Result::ok).collect();
            let hidden = covered(&niri, &monitors);
            for (monitor, hidden) in monitors.into_iter().zip(hidden) {
                let scene = Scene::new(&spec);
                scene.imp().standalone.set(true);
                watch_pointer(
                    &scene,
                    &monitor,
                    |scene| scene.imp().tick.borrow().is_some(),
                    |scene, at| scene.imp().aim.set(at),
                );
                let window = layer_window(&app, &monitor, "yamato-scene", &scene);
                window.set_exclusive_zone(-1);
                for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                    window.set_anchor(edge, true);
                }
                scene.set_active(!hidden);
                window.present();
                made.push((window, scene, monitor));
            }
            scenes.replace(made);
        }
    };
    rebuild();
    display.monitors().connect_items_changed(move |_, _, _, _| rebuild());
    // Windows come and go: a scene stands still under a fullscreen one.
    let (n, sc) = (niri.clone(), scenes.clone());
    on_windows(&niri, move || {
        let scenes = sc.borrow();
        let monitors: Vec<gdk::Monitor> = scenes.iter().map(|(_, _, monitor)| monitor.clone()).collect();
        for ((_, scene, _), hidden) in scenes.iter().zip(covered(&n, &monitors)) {
            scene.set_active(!hidden);
        }
    });

    let path = socket(&std::process::id().to_string())?;
    crate::ipc::serve_at(path, app, move |args| {
        let scenes = scenes.borrow();
        let each = |f: &dyn Fn(&Scene)| scenes.iter().for_each(|(_, scene, _)| f(scene));
        match args.first().map(String::as_str) {
            None => Ok(match scenes.first() {
                Some((_, scene, _)) => {
                    let imp = scene.imp();
                    let hold = if imp.held.get() { ", held" } else { "" };
                    let still = if imp.tick.borrow().is_none() { ", still under a fullscreen window" } else { "" };
                    format!("slide {} of {}{hold}{still}", imp.cur.get() + 1, imp.spec.borrow().slides.len())
                }
                None => "no monitor".into(),
            }),
            Some("next") => {
                each(&|scene| scene.show(scene.imp().cur.get() as i64 + 1));
                Ok("next".into())
            }
            Some("prev") => {
                each(&|scene| scene.show(scene.imp().cur.get() as i64 - 1));
                Ok("prev".into())
            }
            Some("hold") => {
                let held = !scenes.first().is_some_and(|(_, scene, _)| scene.imp().held.get());
                each(&|scene| scene.imp().held.set(held));
                Ok(if held { "held".into() } else { "released".into() })
            }
            Some(other) => match other.parse::<i64>() {
                Ok(n) if n >= 1 => {
                    each(&|scene| scene.show(n - 1));
                    Ok(format!("slide {n}"))
                }
                _ => Err(format!("unknown argument `{other}`")),
            },
        }
    })?;
    // A unit stopped as a whole ends the scene with the shell: it leaves the way
    // the main loop does, and its socket with it.
    glib_unix::unix_signal_add_local_once(15, || leave(0));
    // The shell holds the other end of stdin: when it goes, so does the scene.
    std::thread::Builder::new()
        .name("yamato-scene-stdin".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            leave(0);
        })
        .map_err(|e| format!("scene: thread: {e}"))?;
    Ok(())
}

/// Ends the scene's process at once, its socket with it. Not the usual way out:
/// the GL driver's own teardown at exit races GStreamer's GL thread, still
/// uploading a frame, and crashes (and a core dump of half a gigabyte is
/// written for every scene that stops). The kernel frees what the card held.
fn leave(code: i32) -> ! {
    if let Ok(path) = socket(&std::process::id().to_string()) {
        let _ = std::fs::remove_file(path);
    }
    unsafe extern "C" {
        fn _exit(code: i32) -> !;
    }
    // SAFETY: _exit ends the process without running anything of it; nothing
    // is left half done that another process could see.
    unsafe { _exit(code) }
}

/// Calls `f` a moment after the first of a burst of window events: windows
/// come, go and change size (niri tells a fullscreen one only by that).
fn on_windows(niri: &Niri, f: impl Fn() + 'static) {
    let (pending, f) = (Rc::new(Cell::new(false)), Rc::new(f));
    niri.subscribe(move |changed| {
        if (changed.windows || changed.workspaces || changed.layout) && !pending.replace(true) {
            let (pending, f) = (pending.clone(), f.clone());
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                pending.set(false);
                f();
            });
        }
        glib::ControlFlow::Continue
    });
}

/// Whether a fullscreen window hides the desktop of each of `monitors`. Other
/// windows do not count: a terminal may be see-through, and nothing says which are.
fn covered(niri: &Niri, monitors: &[gdk::Monitor]) -> Vec<bool> {
    let outputs: Vec<Option<glib::GString>> = monitors.iter().map(|monitor| monitor.connector()).collect();
    if matches!(niri.backend(), Backend::Hyprland) {
        // One question for all of them: it is asked on the main loop.
        let replies = crate::hypr::batch(&["j/monitors", "j/clients"]).unwrap_or_default();
        let parse = |reply: &String| serde_json::from_str::<serde_json::Value>(reply).ok();
        let (Some(all), Some(clients)) = (replies.first().and_then(parse), replies.get(1).and_then(parse)) else {
            return vec![false; monitors.len()];
        };
        // By name: a special workspace has no id.
        let name = |workspace: &serde_json::Value| workspace["name"].as_str().filter(|n| !n.is_empty()).map(str::to_owned);
        let hidden: Vec<String> = clients
            .as_array()
            .into_iter()
            .flatten()
            .filter(|client| {
                // 1 is a window made as large as the screen allows, with the bar left.
                let fullscreen = client["fullscreen"].as_i64().map_or(client["fullscreen"] == true, |mode| mode >= 2);
                fullscreen && client["mapped"] != false && client["hidden"] != true
            })
            .filter_map(|client| name(&client["workspace"]))
            .collect();
        return outputs
            .iter()
            .map(|output| {
                let on = output.as_ref().and_then(|output| all.as_array()?.iter().find(|m| m["name"] == output.as_str()));
                on.is_some_and(|on| {
                    [&on["activeWorkspace"], &on["specialWorkspace"]]
                        .into_iter()
                        .filter_map(name)
                        .any(|shown| hidden.contains(&shown))
                })
            })
            .collect();
    }
    let state = niri.state();
    monitors
        .iter()
        .zip(&outputs)
        .map(|(monitor, output)| {
            let Some(workspace) =
                state.workspaces.workspaces.values().find(|w| w.is_active && output.is_some() && w.output.as_deref() == output.as_deref())
            else {
                return false;
            };
            // niri does not say which window is fullscreen; one is as large as the screen.
            let geo = monitor.geometry();
            state
                .windows
                .windows
                .values()
                .filter(|w| w.workspace_id == Some(workspace.id))
                .any(|w| w.layout.window_size.0 >= geo.width() && w.layout.window_size.1 >= geo.height())
        })
        .collect()
}
