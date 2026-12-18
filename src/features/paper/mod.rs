//! Paper wall: a live wallpaper for styles whose meta.toml names `sheets`, a
//! directory of `<scene>.far.png` (paper and sky) and `<scene>.near.png` (land on
//! transparency) from styles/kami/gen_wall.py. Each monitor gets a background
//! layer where both sheets slide sideways as its workspace changes, the near one
//! three times as far, so the land passes in front of the sky. Clouds and birds
//! drift by day, stars fall at night, and every ten minutes another scene fades
//! in (night scenes from 20:00 to 06:00). The nearest tasks hang on it as notes.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features::winter::is_fullscreen_covered;
use crate::niri::{self, Backend};

/// The scale the sheets are drawn for: one 1920 x 1200 screen.
const SHEET_W: f64 = 1920.0;
const SHEET_H: f64 = 1200.0;
/// Workspace 1 shows the left end of the sheets, workspace 10 (and later) the right.
const SPAN: f64 = 9.0;
const EVERY: Duration = Duration::from_secs(600);
const FADE_MS: u32 = 2500;
const FRAME: Duration = Duration::from_millis(100);

static CLOUDS: [&str; 3] = [
    "   .--.\n .(    ).\n(___.__)__)",
    "     .-~~-.\n .-~(      )~-.\n(______________)",
    "  .-.\n (   ).\n(___(__)",
];
static BIRDS: [&str; 2] = ["v    v\n   v", "-    -\n   -"];
static STAR: [&str; 1] = ["*----- -- -  ."];
static TWINKLES: [&str; 3] = ["*", "+", "."];

pub fn init(shell: &Shell) {
    let walls: Rc<RefCell<Vec<Wall>>> = Rc::default();
    let shown: Rc<RefCell<Option<(PathBuf, String)>>> = Rc::default();
    let since = Rc::new(Cell::new(Instant::now()));

    let scene_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    // Builds the walls for the current style, or removes them; a style with the
    // same sheets (kami and yoru) keeps them, so the switch does not blink.
    let rebuild = {
        let (shell, walls, shown, since, scene_timer) =
            (shell.clone(), walls.clone(), shown.clone(), since.clone(), scene_timer.clone());
        move |force: bool| {
            let meta = shell.style().meta();
            let dir = meta.sheets.as_deref().filter(|_| meta.live()).and_then(|d| d.canonicalize().ok());
            let inverted = shell.style().current() == "yoru";
            let same = matches!((&dir, &*shown.borrow()), (Some(d), Some((old, _))) if d == old);
            if same && !force {
                for wall in walls.borrow().iter() {
                    wall.set_inverted(inverted);
                }
                return;
            }
            for wall in walls.take() {
                if let Some(window) = wall.window { window.destroy(); }
            }
            let Some(dir) = dir else {
                shown.take();
                if let Some(id) = scene_timer.take() {
                    id.remove();
                }
                crate::util::trim_heap();
                return;
            };
            let scene = match &*shown.borrow() {
                Some((old, scene)) if *old == dir => Some(scene.clone()),
                _ => pick(&dir, None),
            };
            let Some(scene) = scene else {
                log::warn!("paper: no sheets in {}", dir.display());
                shown.take();
                if let Some(id) = scene_timer.take() {
                    id.remove();
                }
                return;
            };
            if !same {
                since.set(Instant::now());
            }
            *walls.borrow_mut() =
                shell.monitors().iter().map(|m| Wall::new(&shell, m, &dir, &scene, false, inverted)).collect();
            shown.replace(Some((dir, scene)));
            if scene_timer.borrow().is_none() {
                let (walls, shown, since) = (walls.clone(), shown.clone(), since.clone());
                let id = glib::timeout_add_seconds_local(60, move || {
                    let Some((dir, scene)) = shown.borrow().clone() else {
                        return glib::ControlFlow::Break;
                    };
                    if since.get().elapsed() < EVERY && scene.starts_with(kind()) {
                        return glib::ControlFlow::Continue;
                    }
                    if walls.borrow().iter().all(|w| w.covered.get()) {
                        return glib::ControlFlow::Continue;
                    }
                    if let Some(next) = pick(&dir, Some(&scene)) {
                        for wall in walls.borrow().iter() {
                            wall.show(&dir, &next, true);
                        }
                        shown.replace(Some((dir, next)));
                    }
                    since.set(Instant::now());
                    glib::ControlFlow::Continue
                });
                scene_timer.replace(Some(id));
            }
        }
    };
    let rebuild = Rc::new(rebuild);
    rebuild(false);
    let r = rebuild.clone();
    shell.style().connect_changed(move |_| {
        r(false);
        glib::ControlFlow::Continue
    });
    let r = rebuild.clone();
    shell.display().monitors().connect_items_changed(move |_, _, _, _| r(true));

    let (s, w) = (shell.clone(), walls.clone());
    shell.niri().subscribe(move |changed| {
        if changed.workspaces || changed.windows || changed.layout {
            for wall in w.borrow().iter() {
                if changed.workspaces {
                    wall.follow(&s);
                }
                wall.covered.set(is_fullscreen_covered(s.niri(), &wall.monitor));
            }
        }
        glib::ControlFlow::Continue
    });
}

/// The index of the active workspace on `output`; the bar's cat walks by it too.
pub fn active_index(shell: &Shell, output: &str) -> Option<u8> {
    let state = shell.niri().state();
    let list: Vec<_> = match shell.niri().backend() {
        Backend::Hyprland => state.workspaces.workspaces.values().collect(),
        _ => niri::workspaces_on(&state, output),
    };
    list.iter().find(|w| w.is_active && w.output.as_deref() == Some(output)).map(|w| w.idx)
}

fn kind() -> &'static str {
    let hour = glib::DateTime::now_local().map_or(12, |t| t.hour());
    if !(6..20).contains(&hour) { "night-" } else { "day-" }
}

/// A random scene of the hour's kind other than `not`.
fn pick(dir: &Path, not: Option<&str>) -> Option<String> {
    let kind = kind();
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".far.png").map(str::to_owned))
        .collect();
    names.sort();
    let of_kind: Vec<_> = names.iter().filter(|n| n.starts_with(kind)).collect();
    let pool: Vec<_> = if of_kind.is_empty() { names.iter().collect() } else { of_kind };
    let fresh: Vec<_> = pool.iter().filter(|n| Some(n.as_str()) != not).collect();
    let from = if fresh.is_empty() { pool.iter().collect() } else { fresh };
    (!from.is_empty()).then(|| from[glib::random_int_range(0, from.len() as i32) as usize].to_string())
}

/// The same moving sheets and sky inside the picker, without a layer surface
/// or private agenda notes.
pub(super) fn preview(shell: &Shell, monitor: &gdk::Monitor, dir: &Path, name: &str) -> gtk::Widget {
    let scene = if name == "yoru" { "night-1-city" } else { "day-1-mountains" };
    Wall::new(shell, monitor, dir, scene, true, name == "yoru").overlay.upcast()
}

mod sheet_imp {
    use super::*;

    #[derive(Default)]
    pub struct PaperSheet {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub uploaded: Cell<bool>,
        pub size: Cell<(i32, i32)>,
        pub rect: Cell<(f32, f32, f32, f32)>,
        pub inverted: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PaperSheet {
        const NAME: &'static str = "YamatoPaperSheet";
        type Type = super::PaperSheet;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PaperSheet {}

    impl WidgetImpl for PaperSheet {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (w, h) = self.size.get();
            let v = if orientation == gtk::Orientation::Horizontal { w } else { h };
            (v, v, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            if !self.uploaded.get()
                && let Some(renderer) = obj.native().and_then(|n| n.renderer())
            {
                let mut tex_slot = self.texture.borrow_mut();
                if let Some(tex) = tex_slot.as_ref() {
                    let bounds = graphene::Rect::new(0., 0., tex.width() as f32, tex.height() as f32);
                    let node = gsk::TextureNode::new(tex, &bounds).upcast();
                    *tex_slot = Some(renderer.render_texture(&node, Some(&bounds)));
                    self.uploaded.set(true);
                }
            }
            let tex_ref = self.texture.borrow();
            let Some(tex) = tex_ref.as_ref() else { return };
            let (x, y, w, h) = self.rect.get();
            if w <= 0. || h <= 0. {
                return;
            }
            let bounds = graphene::Rect::new(x, y, w, h);
            if self.inverted.get() {
                // Exact CSS `invert(0.94)` folded directly into the texture shader (0 offscreen FBO).
                let matrix = graphene::Matrix::from_float([
                    -0.88, 0.0, 0.0, 0.0,
                    0.0, -0.88, 0.0, 0.0,
                    0.0, 0.0, -0.88, 0.0,
                    0.0, 0.0, 0.0, 1.0,
                ]);
                let offset = graphene::Vec4::new(0.94, 0.94, 0.94, 0.0);
                snapshot.push_color_matrix(&matrix, &offset);
                snapshot.append_texture(tex, &bounds);
                snapshot.pop();
            } else {
                snapshot.append_texture(tex, &bounds);
            }
        }
    }
}

glib::wrapper! {
    pub struct PaperSheet(ObjectSubclass<sheet_imp::PaperSheet>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PaperSheet {
    fn new(texture: gdk::Texture, full_size: (i32, i32), rect: (f32, f32, f32, f32), inverted: bool) -> Self {
        let obj: Self = glib::Object::new();
        let imp = obj.imp();
        imp.texture.replace(Some(texture));
        imp.size.set(full_size);
        imp.rect.set(rect);
        imp.inverted.set(inverted);
        obj
    }

    fn set_inverted(&self, inverted: bool) {
        if self.imp().inverted.replace(inverted) != inverted {
            self.queue_draw();
        }
    }
}

mod sky_imp {
    use super::*;

    #[derive(Default)]
    pub struct SkyCanvas {
        pub size: Cell<(i32, i32)>,
        pub sprites: RefCell<Vec<(gtk::Widget, f32, f32)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SkyCanvas {
        const NAME: &'static str = "YamatoPaperSkyCanvas";
        type Type = super::SkyCanvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SkyCanvas {
        fn dispose(&self) {
            for (child, _, _) in self.sprites.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SkyCanvas {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (w, h) = self.size.get();
            let v = if orientation == gtk::Orientation::Horizontal { w } else { h };
            (v, v, -1, -1)
        }

        fn size_allocate(&self, _width: i32, _height: i32, _baseline: i32) {
            for (child, _, _) in self.sprites.borrow().iter() {
                if child.should_layout() {
                    let (_, nat, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                    let (_, nat_h, _, _) = child.measure(gtk::Orientation::Vertical, nat);
                    child.allocate(nat, nat_h, -1, None);
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            for (child, x, y) in self.sprites.borrow().iter() {
                if child.is_visible() {
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(*x, *y));
                    obj.snapshot_child(child, snapshot);
                    snapshot.restore();
                }
            }
        }
    }
}

glib::wrapper! {
    /// Positions ASCII sky sprites via GSK transforms only (zero GTK relayout per tick).
    pub struct SkyCanvas(ObjectSubclass<sky_imp::SkyCanvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SkyCanvas {
    fn new(width: i32, height: i32) -> Self {
        let obj: Self = glib::Object::new();
        obj.add_css_class("yamato-paper-sky");
        obj.imp().size.set((width, height));
        obj
    }

    fn put(&self, child: &impl IsA<gtk::Widget>, x: f32, y: f32) {
        child.set_parent(self);
        self.imp().sprites.borrow_mut().push((child.clone().upcast(), x, y));
        self.queue_allocate();
    }

    fn move_sprite(&self, child: &impl IsA<gtk::Widget>, x: f32, y: f32) {
        let widget = child.upcast_ref::<gtk::Widget>();
        let mut sprites = self.imp().sprites.borrow_mut();
        if let Some((_, sx, sy)) = sprites.iter_mut().find(|(w, _, _)| w == widget)
            && ((*sx - x).abs() > 0.05 || (*sy - y).abs() > 0.05)
        {
            *sx = x;
            *sy = y;
            drop(sprites);
            self.queue_draw();
        }
    }

    fn remove(&self, child: &impl IsA<gtk::Widget>) {
        let widget = child.upcast_ref::<gtk::Widget>();
        self.imp().sprites.borrow_mut().retain(|(w, _, _)| w != widget);
        widget.unparent();
        self.queue_draw();
    }
}

struct DecodedSheet {
    bytes: glib::Bytes,
    w: i32,
    h: i32,
    stride: usize,
    format: gdk::MemoryFormat,
    full_w: i32,
    full_h: i32,
    y_offset: i32,
}

/// Decodes a sheet PNG off-thread into the smallest exact GPU pixel format:
/// pure grayscale RGB -> `G8` (3× smaller RAM / 4× smaller VRAM); grayscale
/// RGBA -> vertically-cropped `G8a8Premultiplied` (~3–4× smaller).
fn decode_sheet(path: &Path, crop_alpha: bool) -> Option<DecodedSheet> {
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let (w, h) = (pb.width() as usize, pb.height() as usize);
    let stride = pb.rowstride() as usize;
    let alpha = pb.has_alpha();
    let bpp = if alpha { 4 } else { 3 };
    let raw = pb.read_pixel_bytes();
    let src = raw.as_ref();

    let (y0, y1) = if alpha && crop_alpha {
        let mut min_y = h;
        let mut max_y = 0usize;
        for y in 0..h {
            let row = &src[y * stride..y * stride + w * 4];
            if row.chunks_exact(4).any(|p| p[3] != 0) {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if min_y <= max_y { (min_y, max_y + 1) } else { (0, 1) }
    } else {
        (0, h)
    };
    let ch = y1 - y0;

    let mut is_gray = true;
    'gray: for y in y0..y1 {
        let row = &src[y * stride..y * stride + w * bpp];
        for p in row.chunks_exact(bpp) {
            if (!alpha || p[3] != 0) && (p[0] != p[1] || p[0] != p[2]) {
                is_gray = false;
                break 'gray;
            }
        }
    }

    if is_gray && !alpha {
        let mut out = Vec::with_capacity(w * ch);
        for y in y0..y1 {
            let row = &src[y * stride..y * stride + w * 3];
            for p in row.chunks_exact(3) {
                out.push(p[0]);
            }
        }
        Some(DecodedSheet {
            bytes: glib::Bytes::from_owned(out),
            w: w as i32,
            h: ch as i32,
            stride: w,
            format: gdk::MemoryFormat::G8,
            full_w: w as i32,
            full_h: h as i32,
            y_offset: y0 as i32,
        })
    } else if is_gray && alpha {
        let mut out = Vec::with_capacity(w * ch * 2);
        for y in y0..y1 {
            let row = &src[y * stride..y * stride + w * 4];
            for p in row.chunks_exact(4) {
                let a = p[3] as u16;
                out.push(((p[0] as u16 * a + 127) / 255) as u8);
                out.push(p[3]);
            }
        }
        Some(DecodedSheet {
            bytes: glib::Bytes::from_owned(out),
            w: w as i32,
            h: ch as i32,
            stride: w * 2,
            format: gdk::MemoryFormat::G8a8Premultiplied,
            full_w: w as i32,
            full_h: h as i32,
            y_offset: y0 as i32,
        })
    } else if alpha {
        let mut out = Vec::with_capacity(w * ch * 4);
        for y in y0..y1 {
            let row = &src[y * stride..y * stride + w * 4];
            for p in row.chunks_exact(4) {
                let a = p[3] as u16;
                out.push(((p[0] as u16 * a + 127) / 255) as u8);
                out.push(((p[1] as u16 * a + 127) / 255) as u8);
                out.push(((p[2] as u16 * a + 127) / 255) as u8);
                out.push(p[3]);
            }
        }
        Some(DecodedSheet {
            bytes: glib::Bytes::from_owned(out),
            w: w as i32,
            h: ch as i32,
            stride: w * 4,
            format: gdk::MemoryFormat::R8g8b8a8Premultiplied,
            full_w: w as i32,
            full_h: h as i32,
            y_offset: y0 as i32,
        })
    } else {
        Some(DecodedSheet {
            bytes: raw,
            w: w as i32,
            h: h as i32,
            stride,
            format: gdk::MemoryFormat::R8g8b8,
            full_w: w as i32,
            full_h: h as i32,
            y_offset: 0,
        })
    }
}

struct Wall {
    window: Option<gtk::Window>,
    overlay: gtk::Overlay,
    monitor: gdk::Monitor,
    output: String,
    /// Far and near sheets fade in their own stacks, with the sky between them.
    stacks: [gtk::Stack; 2],
    /// Sheet scale on this monitor.
    k: f64,
    /// The monitor's size, for sheets drawn for it.
    size: (i32, i32),
    /// 0 at workspace 1, 1 at the right end of the sheets.
    pan: Anim,
    at: Rc<Cell<f64>>,
    inverted: Rc<Cell<bool>>,
    covered: Rc<Cell<bool>>,
}

impl Wall {
    fn new(shell: &Shell, monitor: &gdk::Monitor, dir: &Path, scene: &str, preview: bool, inverted: bool) -> Wall {
        let geo = monitor.geometry();
        let size = (geo.width(), geo.height());
        let (_, sheet_w, sheet_h) = sheets_for(dir, size);
        let k = (geo.height() as f64 / sheet_h).max(geo.width() as f64 / sheet_w);
        let stacks = [(); 2].map(|_| gtk::Stack::builder().transition_duration(FADE_MS).build());
        let at = Rc::new(Cell::new(0.0));
        let inverted_cell = Rc::new(Cell::new(inverted));
        let covered = Rc::new(Cell::new(!preview && is_fullscreen_covered(shell.niri(), monitor)));
        let sky = Sky::new((sheet_w + SPAN * 40.0) * k, geo.height());
        let overlay = gtk::Overlay::builder().child(&stacks[0]).build();
        overlay.add_overlay(&layer(&sky.canvas, &at));
        overlay.add_overlay(&stacks[1]);
        let window = if preview {
            overlay.add_css_class("yamato-paper");
            None
        } else {
            if let Some(notes) = crate::features::agenda::paper_notes(shell) {
                overlay.add_overlay(&notes);
            }
            let window = gtk::Window::builder()
                .application(shell.app())
                .css_classes(["yamato-paper"])
                .child(&overlay)
                .build();
            window.init_layer_shell();
            window.set_namespace(Some("yamato-paper"));
            window.set_layer(Layer::Background);
            window.set_monitor(Some(monitor));
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_exclusive_zone(-1);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(edge, true);
            }
            window.connect_realize(|w| {
                if let Some(surface) = w.surface() {
                    surface.set_input_region(Some(&gtk::cairo::Region::create()));
                }
            });

            Some(window)
        };
        let pan = Anim::new(&overlay, 0.0, Motion::Calm).with_epsilon(0.0005);
        let (o, a) = (overlay.downgrade(), at.clone());
        pan.connect_update(move |t| {
            a.set(t);
            if let Some(o) = o.upgrade() { place_all(o.upcast_ref(), t); }
        });
        let wall = Wall {
            window,
            overlay,
            monitor: monitor.clone(),
            output: monitor.connector().map(|c| c.to_string()).unwrap_or_default(),
            stacks,
            k,
            size,
            pan,
            at,
            inverted: inverted_cell,
            covered: covered.clone(),
        };
        wall.show(dir, scene, false);
        if let Some(t) = wall.target(shell) {
            wall.at.set(t);
            wall.pan.jump(t);
        }
        sky.run(&wall.overlay, covered);
        if let Some(window) = &wall.window {
            window.present();
        } else {
            let pan = wall.pan.clone();
            wall.overlay.connect_map(move |_| {
                let from = pan.value();
                pan.animate_to(if from < 0.5 { from + 0.17 } else { from - 0.17 });
            });
        }
        wall
    }

    fn set_inverted(&self, inverted: bool) {
        if self.inverted.replace(inverted) == inverted {
            return;
        }
        set_sheets_inverted(self.overlay.upcast_ref(), inverted);
    }

    /// Where this monitor's active workspace puts the sheets.
    fn target(&self, shell: &Shell) -> Option<f64> {
        let idx = active_index(shell, &self.output)?;
        Some(((idx.max(1) - 1) as f64 / SPAN).min(1.0))
    }

    fn follow(&self, shell: &Shell) {
        if let Some(t) = self.target(shell)
            && (t - self.pan.target()).abs() > 1e-6
        {
            self.pan.animate_to(t);
        }
    }

    /// Puts `scene` up, decoding PNGs off the main thread into compact G8/G8A8
    /// textures and fading in when `fade`.
    fn show(&self, dir: &Path, scene: &str, fade: bool) {
        let (dir, _, _) = sheets_for(dir, self.size);
        for (stack, which) in self.stacks.iter().zip(["far", "near"]) {
            let path = dir.join(format!("{scene}.{which}.png"));
            let crop_alpha = which == "near";
            let stack_weak = stack.downgrade();
            let at = self.at.clone();
            let inverted = self.inverted.clone();
            let k = self.k;
            let label = format!("{scene}.{which}.png");
            glib::spawn_future_local(async move {
                let decoded = gtk::gio::spawn_blocking(move || decode_sheet(&path, crop_alpha))
                    .await
                    .ok()
                    .flatten();
                let Some(stack) = stack_weak.upgrade() else { return };
                let Some(d) = decoded else {
                    log::warn!("paper: failed to load {label}");
                    return;
                };
                let texture: gdk::Texture =
                    gdk::MemoryTexture::new(d.w, d.h, d.format, &d.bytes, d.stride).into();
                let full_w = (d.full_w as f64 * k).ceil() as i32;
                let full_h = (d.full_h as f64 * k).ceil() as i32;
                let rect = (
                    0.0,
                    (d.y_offset as f64 * k) as f32,
                    (d.w as f64 * k).ceil() as f32,
                    (d.h as f64 * k).ceil() as f32,
                );
                let sheet = PaperSheet::new(texture, (full_w, full_h), rect, inverted.get());
                let page = layer(&sheet, &at);
                let old = stack.visible_child();
                stack.add_child(&page);
                stack.set_transition_type(if fade {
                    gtk::StackTransitionType::Crossfade
                } else {
                    gtk::StackTransitionType::None
                });
                stack.set_visible_child(&page);
                if let Some(old) = old {
                    let stack = stack.downgrade();
                    glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 200), move || {
                        if let Some(stack) = stack.upgrade()
                            && old.parent().as_ref() == Some(stack.upcast_ref())
                        {
                            stack.remove(&old);
                        }
                    });
                }
            });
        }
    }
}

fn set_sheets_inverted(root: &gtk::Widget, inverted: bool) {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(sheet) = widget.downcast_ref::<PaperSheet>() {
            sheet.set_inverted(inverted);
        }
        set_sheets_inverted(&widget, inverted);
        child = widget.next_sibling();
    }
}

/// Sheets drawn for this monitor's size (`sheets/2560x1080/`, from
/// `gen_wall.py FONT sheets/2560x1080 2560x1080`) show 1:1 and stay sharp;
/// otherwise the 1920 x 1200 ones are scaled to cover the monitor.
fn sheets_for(dir: &Path, (width, height): (i32, i32)) -> (PathBuf, f64, f64) {
    let native = dir.join(format!("{width}x{height}"));
    if native.is_dir() {
        (native, width as f64, height as f64)
    } else {
        (dir.to_owned(), SHEET_W, SHEET_H)
    }
}

/// A sheet in a frame its size does not stretch, panned with `at`.
fn layer(child: &impl IsA<gtk::Widget>, at: &Rc<Cell<f64>>) -> gtk::ScrolledWindow {
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::External)
        .can_target(false)
        .child(child)
        .build();
    let at = at.clone();
    scrolled.hadjustment().connect_changed(move |adj| place(adj, at.get()));
    // Sheets taller than the monitor keep their land: show the bottom.
    scrolled.vadjustment().connect_changed(|adj| place(adj, 1.0));
    scrolled
}

fn place(adj: &gtk::Adjustment, t: f64) {
    adj.set_value(t * (adj.upper() - adj.page_size()).max(0.0));
}

fn place_all(root: &gtk::Widget, t: f64) {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(scrolled) = widget.downcast_ref::<gtk::ScrolledWindow>() {
            place(&scrolled.hadjustment(), t);
        }
        place_all(&widget, t);
        child = widget.next_sibling();
    }
}

/// Live things in the sky, on a layer that pans with the far sheet.
struct Sky {
    canvas: SkyCanvas,
    width: f64,
}

struct Sprite {
    label: gtk::Label,
    x: f64,
    y: f64,
    /// px per second; negative goes left.
    speed: f64,
    /// Seconds left for a passing sprite; clouds live forever.
    life: Option<f64>,
    frames: &'static [&'static str],
}

impl Sky {
    /// The sky is as tall as the monitor, so sprites keep to its top even where
    /// a wide monitor crops the top of the sheets.
    /// `width` is the far sheet's on this monitor.
    fn new(width: f64, height: i32) -> Sky {
        let canvas = SkyCanvas::new(width.ceil() as i32, height);
        Sky { canvas, width }
    }

    /// Moves the sprites on a timer while the window lives; clouds hide at night,
    /// when the twinkling stars come out instead.
    fn run(self, window: &gtk::Overlay, covered: Rc<Cell<bool>>) {
        let (canvas, width) = (self.canvas, self.width);
        // A monitor that has just appeared can report 0 x 0; its sky would have
        // a negative span (the clamps below panic on it), so it stays empty.
        if width < 640.0 {
            return;
        }
        let mut sprites: Vec<Sprite> = (0..CLOUDS.len())
            .map(|i| {
                let x = width * (0.1 + 0.3 * i as f64) + glib::random_double_range(-80.0, 80.0);
                let y = glib::random_double_range(40.0, 260.0);
                let speed = glib::random_double_range(12.0, 22.0);
                add(&canvas, &CLOUDS[i..=i], "cloud", x, y, speed, None)
            })
            .collect();
        let twinkles: Vec<gtk::Label> = (0..36)
            .map(|i| {
                let x = width * (i as f64 + glib::random_double_range(0.1, 0.9)) / 36.0;
                let y = glib::random_double_range(20.0, 460.0);
                let frame = &TWINKLES[i % TWINKLES.len()..][..1];
                add(&canvas, frame, "twinkle", x.min(width - 20.0), y, 0.0, None).label
            })
            .collect();
        let weak = window.downgrade();
        let mut last = Instant::now();
        let mut flap = 0.0;
        let mut was_night: Option<bool> = None;
        let mut next_event = glib::random_double_range(3.0, 8.0);
        glib::timeout_add_local(FRAME, move || {
            let Some(win) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !win.is_visible() || covered.get() || !crate::anim::motion().enabled {
                last = Instant::now();
                return glib::ControlFlow::Continue;
            }
            let dt = last.elapsed().as_secs_f64().min(0.5);
            last = Instant::now();
            flap += dt;
            let flip = flap > 0.35;
            if flip {
                flap = 0.0;
            }
            let night = kind() == "night-";
            let mode_changed = was_night.replace(night) != Some(night);
            if mode_changed {
                for star in &twinkles {
                    star.set_visible(night);
                }
                for s in &sprites {
                    if s.life.is_none() {
                        s.label.set_visible(!night);
                    }
                }
            }
            if flip && night {
                for (i, star) in twinkles.iter().enumerate() {
                    if glib::random_int_range(0, 3) == 0 || star.opacity() == 0.0 {
                        star.set_opacity(glib::random_double_range(0.15, 1.0));
                    }
                    if glib::random_int_range(0, 40) == 0 {
                        star.set_label(TWINKLES[(i + glib::random_int_range(1, 3) as usize) % TWINKLES.len()]);
                    }
                }
            }
            next_event -= dt;
            if next_event <= 0.0 {
                let sprite = if night {
                    next_event = glib::random_double_range(3.0, 9.0);
                    let x = glib::random_double_range(width * 0.3, width * 0.95);
                    let y = glib::random_double_range(30.0, 400.0);
                    add(&canvas, &STAR, "star", x, y, -300.0, Some(2.2))
                } else {
                    next_event = glib::random_double_range(12.0, 30.0);
                    let left = glib::random_int_range(0, 2) == 0;
                    let y = glib::random_double_range(120.0, 420.0);
                    let (x, speed) = if left { (width - 330.0, -60.0) } else { (10.0, 60.0) };
                    add(&canvas, &BIRDS, "birds", x, y, speed, Some((width - 340.0) / 60.0))
                };
                sprites.push(sprite);
            }
            sprites.retain_mut(|s| {
                if s.life.is_none() && night {
                    return true;
                }
                s.x += s.speed * dt;
                if let Some(life) = s.life.as_mut() {
                    *life -= dt;
                    if *life <= 0.0 {
                        canvas.remove(&s.label);
                        return false;
                    }
                    s.label.set_opacity(fade_ends(*life, 0.4));
                } else {
                    // Clouds wrap round, fading out near the ends of the sky.
                    let span = width - 320.0;
                    s.x = s.x.rem_euclid(span);
                    s.label.set_opacity(fade_ends(s.x.min(span - s.x), 120.0));
                }
                if flip && s.frames.len() > 1 {
                    let i = s.frames.iter().position(|f| *f == s.label.label()).unwrap_or(0);
                    s.label.set_label(s.frames[(i + 1) % s.frames.len()]);
                }
                canvas.move_sprite(&s.label, s.x.clamp(0.0, width - 320.0) as f32, s.y as f32);
                true
            });
            glib::ControlFlow::Continue
        });
    }
}

/// Opacity that rises over the first `ramp` units of `left` (time or distance).
fn fade_ends(left: f64, ramp: f64) -> f64 {
    (left / ramp).clamp(0.0, 1.0)
}

fn add(canvas: &SkyCanvas, frames: &'static [&'static str], class: &str, x: f64, y: f64, speed: f64, life: Option<f64>) -> Sprite {
    let label = gtk::Label::builder()
        .label(frames[0])
        .css_classes(["yamato-paper-sprite", class])
        .xalign(0.0)
        .build();
    canvas.put(&label, x as f32, y as f32);
    Sprite { label, x, y, speed, life, frames }
}
