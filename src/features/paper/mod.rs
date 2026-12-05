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

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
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
            let dir = shell.style().meta().sheets.as_deref().and_then(|d| d.canonicalize().ok());
            let same = matches!((&dir, &*shown.borrow()), (Some(d), Some((old, _))) if d == old);
            if same && !force {
                return;
            }
            for wall in walls.take() {
                wall.window.destroy();
            }
            let Some(dir) = dir else {
                shown.take();
                if let Some(id) = scene_timer.take() {
                    id.remove();
                }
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
            *walls.borrow_mut() = shell.monitors().iter().map(|m| Wall::new(&shell, m, &dir, &scene)).collect();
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
        if changed.workspaces {
            for wall in w.borrow().iter() {
                wall.follow(&s);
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

struct Wall {
    window: gtk::Window,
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
}

impl Wall {
    fn new(shell: &Shell, monitor: &gdk::Monitor, dir: &Path, scene: &str) -> Wall {
        let geo = monitor.geometry();
        let size = (geo.width(), geo.height());
        let (_, sheet_w, sheet_h) = sheets_for(dir, size);
        let k = (geo.height() as f64 / sheet_h).max(geo.width() as f64 / sheet_w);
        let stacks = [(); 2].map(|_| gtk::Stack::builder().transition_duration(FADE_MS).build());
        let at = Rc::new(Cell::new(0.0));
        let sky = Sky::new((sheet_w + SPAN * 40.0) * k, geo.height());
        let overlay = gtk::Overlay::builder().child(&stacks[0]).build();
        overlay.add_overlay(&layer(&sky.fixed, &at));
        overlay.add_overlay(&stacks[1]);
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

        let pan = Anim::new(&window, 0.0, Motion::Calm).with_epsilon(0.0005);
        let (o, a) = (overlay.clone(), at.clone());
        pan.connect_update(move |t| {
            a.set(t);
            place_all(o.upcast_ref(), t);
        });
        let wall = Wall {
            window,
            output: monitor.connector().map(|c| c.to_string()).unwrap_or_default(),
            stacks,
            k,
            size,
            pan,
            at,
        };
        wall.show(dir, scene, false);
        if let Some(t) = wall.target(shell) {
            wall.at.set(t);
            wall.pan.jump(t);
        }
        sky.run(&wall.window);
        wall.window.present();
        wall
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

    /// Puts `scene` up, decoding PNGs off the main thread and fading in when `fade`.
    fn show(&self, dir: &Path, scene: &str, fade: bool) {
        let (dir, _, _) = sheets_for(dir, self.size);
        for (stack, which) in self.stacks.iter().zip(["far", "near"]) {
            let path = dir.join(format!("{scene}.{which}.png"));
            let stack_weak = stack.downgrade();
            let at = self.at.clone();
            let k = self.k;
            let label = format!("{scene}.{which}.png");
            glib::spawn_future_local(async move {
                let decoded = gtk::gio::spawn_blocking(move || {
                    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(&path).ok()?;
                    Some((pb.read_pixel_bytes(), pb.width(), pb.height(), pb.rowstride() as usize, pb.has_alpha()))
                })
                .await
                .ok()
                .flatten();
                let Some(stack) = stack_weak.upgrade() else { return };
                let picture = gtk::Picture::builder()
                    .content_fit(gtk::ContentFit::Fill)
                    .can_shrink(true)
                    .build();
                match decoded {
                    Some((bytes, w, h, stride, alpha)) => {
                        let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                        let texture: gdk::Texture = gdk::MemoryTexture::new(w, h, format, &bytes, stride).into();
                        picture.set_size_request((w as f64 * k).ceil() as i32, (h as f64 * k).ceil() as i32);
                        picture.set_paintable(Some(&texture));
                    }
                    None => log::warn!("paper: failed to load {label}"),
                }
                let page = layer(&picture, &at);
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
    fixed: gtk::Fixed,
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
        let fixed = gtk::Fixed::builder().css_classes(["yamato-paper-sky"]).build();
        fixed.set_size_request(width.ceil() as i32, height);
        Sky { fixed, width }
    }

    /// Moves the sprites on a timer while the window lives; clouds hide at night,
    /// when the twinkling stars come out instead.
    fn run(self, window: &gtk::Window) {
        let (fixed, width) = (self.fixed, self.width);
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
                add(&fixed, &CLOUDS[i..=i], "cloud", x, y, speed, None)
            })
            .collect();
        let twinkles: Vec<gtk::Label> = (0..36)
            .map(|i| {
                let x = width * (i as f64 + glib::random_double_range(0.1, 0.9)) / 36.0;
                let y = glib::random_double_range(20.0, 460.0);
                let frame = &TWINKLES[i % TWINKLES.len()..][..1];
                add(&fixed, frame, "twinkle", x.min(width - 20.0), y, 0.0, None).label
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
            if !win.is_visible() {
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
                    add(&fixed, &STAR, "star", x, y, -300.0, Some(2.2))
                } else {
                    next_event = glib::random_double_range(12.0, 30.0);
                    let left = glib::random_int_range(0, 2) == 0;
                    let y = glib::random_double_range(120.0, 420.0);
                    let (x, speed) = if left { (width - 330.0, -60.0) } else { (10.0, 60.0) };
                    add(&fixed, &BIRDS, "birds", x, y, speed, Some((width - 340.0) / 60.0))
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
                        fixed.remove(&s.label);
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
                fixed.move_(&s.label, s.x.clamp(0.0, width - 320.0), s.y);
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

fn add(fixed: &gtk::Fixed, frames: &'static [&'static str], class: &str, x: f64, y: f64, speed: f64, life: Option<f64>) -> Sprite {
    let label = gtk::Label::builder()
        .label(frames[0])
        .css_classes(["yamato-paper-sprite", class])
        .xalign(0.0)
        .build();
    fixed.put(&label, x, y);
    Sprite { label, x, y, speed, life, frames }
}
