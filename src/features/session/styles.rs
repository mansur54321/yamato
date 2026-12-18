//! The picker is a full-size, temporary desktop on the focused output. The
//! same widget builders draw the clock, bar and player. Only Enter or clicking
//! the centre print exports a style, starts its services and replaces the wall.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, gio, glib, prelude::*};

use super::{DEFAULT_EMBLEM, carousel::Carousel, non_empty};
use crate::app::Shell;
use crate::bar::Bar;
use crate::features::{media::frequency, paper, rail, scene, wallpaper::thumbs, winter, workspaces};
use crate::panel::{Panel, Placement};
use crate::style::{self, Layout, Meta};
use crate::util;
use crate::widgets::Reveal;

struct Entry {
    name: String,
    meta: Meta,
    path: Option<PathBuf>,
    picture: gtk::Picture,
}

impl Entry {
    fn responsive(&self) -> bool {
        !self.meta.live() && self.path.as_deref().is_some_and(frequency::matches)
    }

    fn animated(&self) -> bool {
        self.meta.live() || self.meta.snow || self.meta.garland || self.meta.bokeh
            || self.responsive()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Arrangement {
    layout: Layout,
    desk: bool,
    cat: bool,
}

struct Picker {
    shell: Shell,
    entries: RefCell<Vec<Entry>>,
    selected: Cell<usize>,
    generation: Cell<u64>,
    layouts: RefCell<Vec<(Arrangement, gtk::Overlay)>>,
    stage: gtk::Overlay,
    live: gtk::Overlay,
    wallpaper: gtk::Stack,
    shown: RefCell<Option<PathBuf>>,
    sharp: Cell<bool>,
    thumbs: thumbs::Loader,
    carousel: Carousel,
    count: gtk::Label,
    controls: gtk::Box,
    peek: crate::anim::Anim,
    message: gtk::Label,
}

pub fn panel(shell: &Shell) -> Panel {
    let wallpaper = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(185)
        .css_classes(["picker-background"])
        .build();
    for slot in ["one", "two"] {
        wallpaper.add_named(&picture(), Some(slot));
    }
    wallpaper.connect_transition_running_notify(|stack| {
        if !stack.is_transition_running() {
            let active = stack.visible_child_name();
            for slot in ["one", "two"] {
                if active.as_deref() != Some(slot)
                    && let Some(pic) = stack.child_by_name(slot).and_downcast::<gtk::Picture>()
                {
                    pic.set_paintable(gdk::Paintable::NONE);
                }
            }
        }
    });
    let stage = gtk::Overlay::builder().child(&wallpaper).vexpand(true).hexpand(true).build();
    let live = gtk::Overlay::builder().can_target(false).overflow(gtk::Overflow::Hidden).build();
    stage.add_overlay(&live);
    let layers = gtk::Overlay::new();
    layers.set_can_target(false);
    stage.add_overlay(&layers);

    let menu = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["picker-menu"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let carousel: Carousel = glib::Object::new();
    carousel.set_focusable(true);
    util::set_pointer(&carousel);
    menu.append(&carousel);
    let message = gtk::Label::builder().css_classes(["picker-error"]).visible(false).build();
    menu.append(&message);
    let shortcuts = gtk::Box::builder().css_classes(["picker-keys"]).halign(gtk::Align::Center).build();
    let arrow = |icon, tip| {
        let b = gtk::Button::builder().child(&util::icon(icon)).tooltip_text(tip).focusable(false)
            .css_classes(["picker-arrow"]).build();
        util::set_pointer(&b);
        b
    };
    let back = arrow("chevron_left", t!("Previous style · ←"));
    let forward = arrow("chevron_right", t!("Next style · →"));
    let count = gtk::Label::builder().css_classes(["picker-count"]).width_chars(7).build();
    shortcuts.append(&back);
    shortcuts.append(&count);
    shortcuts.append(&forward);
    let [peek_button, apply, cancel] = [(t!("Space"), t!("Peek")), ("Enter", t!("Choose")), ("Esc", t!("Cancel"))]
        .map(|(key, action)| {
            let legend = gtk::Box::builder().spacing(7).build();
            legend.append(&gtk::Label::builder().label(key).css_classes(["picker-key"]).build());
            legend.append(&gtk::Label::new(Some(action)));
            let button = gtk::Button::builder().child(&legend).focusable(false).css_classes(["picker-action"]).build();
            util::set_pointer(&button);
            shortcuts.append(&button);
            button
        });
    apply.add_css_class("picker-apply");
    peek_button.set_tooltip_text(Some(t!("Hold to see the desktop")));
    menu.append(&shortcuts);
    stage.add_overlay(&menu);
    let panel = Panel::new(shell, "styles", Placement::Full, Reveal::Dissolve, &stage);
    let (loader, results) = thumbs::Loader::new();
    let peek = crate::anim::Anim::new(&menu, 1., crate::anim::Motion::Quick);
    let fading = menu.downgrade();
    peek.connect_update(move |v| {
        if let Some(menu) = fading.upgrade() {
            menu.set_opacity(v.clamp(0., 1.));
        }
    });
    let picker = Rc::new(Picker {
        shell: shell.clone(),
        entries: RefCell::default(),
        selected: Cell::new(0),
        generation: Cell::new(0),
        layouts: RefCell::default(),
        stage: layers,
        live,
        wallpaper,
        shown: RefCell::default(),
        sharp: Cell::new(false),
        thumbs: loader,
        carousel: carousel.clone(),
        count,
        controls: menu,
        peek,
        message,
    });
    let weak = Rc::downgrade(&picker);
    glib::spawn_future_local(async move {
        while let Ok((path, result)) = results.recv().await {
            let Some(p) = weak.upgrade() else { break };
            if p.thumbs.answered(&path) {
                if let thumbs::Outcome::Done(decoded) = result {
                    p.thumbnail(Path::new(&path), &decoded.texture());
                } else if matches!(result, thumbs::Outcome::Skipped) {
                    p.thumbs.want(&path, true);
                }
            }
        }
    });
    let p = picker.clone();
    panel.connect_opened(move || p.start());
    let p = picker.clone();
    panel.connect_closed(move || p.invalidate());
    let p = picker.clone();
    panel.connect_hidden(move || p.finish());
    let s = shell.clone();
    shell.style().connect_changed(move |_| {
        if s.is_panel_open("styles") {
            let _ = s.close_panel("styles");
        }
        glib::ControlFlow::Continue
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let p = picker.clone();
    keys.connect_key_pressed(move |_, key, _, _| p.key(key));
    let p = picker.clone();
    keys.connect_key_released(move |_, key, _, _| {
        if matches!(key, gdk::Key::space | gdk::Key::KP_Space) {
            p.controls.set_can_target(true);
            p.peek.animate_to(1.);
        }
    });
    panel.window().add_controller(keys);
    let tap = gtk::GestureClick::builder().button(0).build();
    let p = picker.clone();
    tap.connect_released(move |_, _, _, _| {
        let _ = p.shell.close_panel("styles");
    });
    picker.wallpaper.add_controller(tap);
    for (arrow, delta) in [(back, -1), (forward, 1)] {
        let p = picker.clone();
        arrow.connect_clicked(move |_| p.step(delta));
    }
    let p = picker.clone();
    apply.connect_clicked(move |_| p.accept());
    let p = picker.clone();
    cancel.connect_clicked(move |_| { let _ = p.shell.close_panel("styles"); });
    let hold = gtk::GestureClick::new();
    hold.set_propagation_phase(gtk::PropagationPhase::Capture);
    let p = picker.clone();
    hold.connect_pressed(move |_, _, _, _| p.peek.animate_to(0.));
    let p = picker.clone();
    hold.connect_released(move |_, _, _, _| p.peek.animate_to(1.));
    let p = picker.clone();
    hold.connect_cancel(move |_, _| p.peek.animate_to(1.));
    peek_button.add_controller(hold);

    let drag = gtk::GestureDrag::new();
    let anchor = Rc::new(Cell::new(None));
    let (p, a) = (picker.clone(), anchor.clone());
    drag.connect_drag_begin(move |_, x, y| {
        a.set(Some((x, y, p.carousel.position(), false)));
    });
    let (p, a) = (picker.clone(), anchor.clone());
    drag.connect_drag_update(move |_, dx, dy| {
        let Some((x, y, start, moved)) = a.get() else { return };
        if !moved && dx.abs().max(dy.abs()) < 7. { return; }
        a.set(Some((x, y, start, true)));
        let at = p.carousel.drag_position(start, dx);
        if let Some(i) = next_index(0, at.round() as i32, p.entries.borrow().len()) {
            p.select(i, true);
            p.carousel.follow(at);
        }
    });
    let (p, a) = (picker.clone(), anchor.clone());
    drag.connect_cancel(move |_, _| {
        a.take();
        p.carousel.select(p.selected.get(), true);
    });
    let p = picker.clone();
    drag.connect_drag_end(move |_, dx, dy| {
        let Some((x, y, _, moved)) = anchor.take() else { return };
        if moved || dx.abs().max(dy.abs()) >= 7. {
            p.carousel.select(p.selected.get(), true);
        } else if let Some(i) = p.carousel.hit(x, y) {
            if p.selected.get() == i { p.accept(); } else { p.select(i, true); }
        }
    });
    carousel.add_controller(drag);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    let carry = Cell::new(0.);
    let p = picker.clone();
    scroll.connect_scroll(move |_, dx, dy| {
        let (step, rest) = workspaces::notches(carry.get(), if dx.abs() > dy.abs() { dx } else { dy });
        carry.set(rest);
        if step != 0 {
            p.step(step);
        }
        glib::Propagation::Stop
    });
    stage.add_controller(scroll);
    shell.provide(picker);
    panel
}

pub(super) fn scroll(shell: &Shell, step: i32) {
    if shell.open_panel("styles").is_ok()
        && let Some(picker) = shell.get::<Picker>()
    {
        picker.step(step);
    }
}

fn picture() -> gtk::Picture {
    gtk::Picture::builder()
        .can_shrink(true)
        .content_fit(gtk::ContentFit::Cover)
        .can_target(false)
        .hexpand(true)
        .vexpand(true)
        .build()
}

fn print(entry: &Entry, saved: bool) -> gtk::Widget {
    let cover =
        gtk::Overlay::builder().css_classes(["picker-print"]).hexpand(true).overflow(gtk::Overflow::Hidden).build();
    let tint = gtk::Box::builder().css_classes(["picker-caption"]).orientation(gtk::Orientation::Vertical).build();
    if entry.animated() {
        let live = util::icon(if entry.responsive() {
            "graphic_eq"
        } else {
            "motion_photos_on"
        });
        live.set_halign(gtk::Align::End);
        live.add_css_class("picker-live");
        tint.append(&live);
    }
    let emblem = non_empty(&entry.meta.emblem).unwrap_or(DEFAULT_EMBLEM);
    let title = non_empty(&entry.meta.title).unwrap_or(&entry.name);
    let title = title.split_once(' ').filter(|(mark, _)| mark.starts_with(emblem)).map_or(title, |(_, name)| name);
    let foot = gtk::Box::builder().valign(gtk::Align::End).halign(gtk::Align::Center)
        .vexpand(true).spacing(11).build();
    if entry.meta.wallpaper.is_some() {
        cover.add_overlay(&entry.picture);
        foot.append(&gtk::Label::builder().label(emblem).css_classes(["picker-emblem"]).build());
    } else {
        // Styles that follow the user's wallpaper would have identical prints.
        cover.add_css_class(&format!("print-{}", entry.name));
        if entry.meta.sheets.is_some() {
            cover.add_overlay(&entry.picture);
        }
        let seal = gtk::Label::builder().label(emblem).css_classes(["picker-seal"]).build();
        cover.add_overlay(&seal);
    }
    foot.append(
        &gtk::Label::builder()
            .label(title)
            .css_classes(["picker-title"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.)
            .hexpand(true)
            .build(),
    );
    if saved {
        let check = util::icon("check_circle");
        check.add_css_class("picker-check");
        foot.append(&check);
    }
    tint.append(&foot);
    let layout = match entry.meta.layout() {
        Layout::Split => t!("Three blocks on top"),
        Layout::Rail => t!("Vertical bar"),
        Layout::Ii => t!("ii bar"),
        Layout::Bar => t!("Yamato bar"),
    };
    let label = if entry.responsive() {
        t!("{} · To the rhythm of the music", layout)
    } else if entry.animated() {
        t!("{} · Live background", layout)
    } else { layout.to_owned() };
    tint.append(&gtk::Label::builder().label(label).css_classes(["picker-layout"]).build());
    cover.add_overlay(&tint);
    let rim = gtk::Box::builder().css_classes(["picker-rim"]).build();
    rim.append(&cover);
    rim.upcast()
}

fn image(name: &str, meta: &Meta, current: bool, last: Option<&Path>) -> Option<PathBuf> {
    if meta.live()
        && let Some(dir) = &meta.sheets
    {
        let scene = if name == "yoru" { "night-1-city" } else { "day-1-mountains" };
        let sheet = dir.join(format!("{scene}.far.png"));
        if sheet.is_file() {
            return Some(sheet);
        }
    }
    if current && let Some(path) = last {
        return Some(path.to_owned());
    }
    meta.background().or_else(style::user_wallpaper).or_else(|| last.map(Path::to_owned))
}

fn next_index(i: usize, step: i32, n: usize) -> Option<usize> {
    (n > 0).then(|| (i as i64 + i64::from(step)).rem_euclid(n as i64) as usize)
}

impl Picker {
    fn start(self: &Rc<Self>) {
        self.finish();
        self.controls.set_can_target(true);
        self.peek.jump(1.);
        self.message.set_visible(false);
        let Some(output) = self.shell.focused_monitor() else { return };
        let width = output.geometry().width();
        self.carousel.set_width(carousel_width(width));
        let last = style::displayed_image(output.connector().as_deref());
        let current = self.shell.style().current();
        let mut entries = Vec::new();
        let mut covers = Vec::new();
        let mut active = 0;
        for name in self.shell.style().list() {
            let meta = match style::read_meta(&name) {
                Ok(meta) => meta,
                Err(e) => {
                    log::warn!("picker: {e}");
                    continue;
                }
            };
            let saved = name == current;
            if saved {
                active = entries.len();
            }
            let path = image(&name, &meta, saved, last.as_deref());
            let picture = picture();
            if name == "yoru" && meta.live() {
                picture.add_css_class("picker-night");
            }
            let entry = Entry { name, meta, path, picture };
            covers.push(print(&entry, saved));
            entries.push(entry);
        }
        if entries.is_empty() {
            self.error(t!("No styles found"));
            return;
        }
        self.entries.replace(entries);
        self.request_neighbors(active);
        self.carousel.set_covers(covers);
        for bar in self.shell.bars() {
            bar.pin_zone(true);
        }
        self.select(active, false);
        self.carousel.grab_focus();
    }

    fn invalidate(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.live.set_child(gtk::Widget::NONE);
    }

    fn finish(&self) {
        self.invalidate();
        self.shell.style().end_preview();
        if !self.entries.borrow().is_empty() {
            for bar in self.shell.bars() {
                bar.pin_zone(false);
            }
        }
        for entry in self.entries.take() {
            if let Some(path) = entry.path {
                self.thumbs.unwant(&path.to_string_lossy());
            }
        }
        self.carousel.set_covers(Vec::new());
        for (_, layout) in self.layouts.take() {
            self.stage.remove_overlay(&layout);
        }
        for slot in ["one", "two"] {
            if let Some(pic) = self.wallpaper.child_by_name(slot).and_downcast::<gtk::Picture>() {
                pic.set_paintable(gdk::Paintable::NONE);
            }
        }
        self.shown.take();
        util::trim_heap();
    }

    /// Queues thumbnails only for the visible center print and its immediate neighbours.
    fn request_neighbors(&self, center: usize) {
        let entries = self.entries.borrow();
        let len = entries.len();
        if len == 0 {
            return;
        }
        for step in [0, -1, 1, -2, 2] {
            if let Some(i) = next_index(center, step, len)
                && entries[i].picture.paintable().is_none()
                && let Some(path) = &entries[i].path
            {
                self.thumbs.want(&path.to_string_lossy(), true);
            }
        }
    }

    fn error(&self, message: &str) {
        self.message.set_label(message);
        self.message.set_visible(true);
    }

    fn key(self: &Rc<Self>, key: gdk::Key) -> glib::Propagation {
        use gdk::Key;
        match key {
            Key::Right | Key::Down | Key::Tab => self.step(1),
            Key::Left | Key::Up | Key::ISO_Left_Tab => self.step(-1),
            Key::Home => self.select(0, true),
            Key::End => self.select(self.entries.borrow().len().saturating_sub(1), true),
            Key::space | Key::KP_Space => {
                self.controls.set_can_target(false);
                self.peek.animate_to(0.);
            }
            Key::Return | Key::KP_Enter | Key::ISO_Enter => self.accept(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn step(self: &Rc<Self>, amount: i32) {
        let len = self.entries.borrow().len();
        if let Some(i) = next_index(self.selected.get(), amount, len) {
            self.select(i, true);
        }
    }

    fn accept(&self) {
        let name = self.entries.borrow().get(self.selected.get()).map(|e| e.name.clone());
        let Some(name) = name else { return };
        if name != self.shell.style().current()
            && let Err(e) = self.shell.style().apply(&name)
        {
            self.error(&e);
            return;
        }
        let _ = self.shell.close_panel("styles");
    }

    fn select(self: &Rc<Self>, i: usize, animate: bool) {
        if !self.shell.is_panel_open("styles") || (animate && self.selected.get() == i) {
            return;
        }
        let entries = self.entries.borrow();
        let Some(entry) = entries.get(i) else { return };
        let Some(output) = self.shell.focused_monitor() else { return };
        let style = self.shell.style();
        if entry.name == style.current() {
            style.end_preview();
        } else if let Err(e) = style.preview(&entry.name, &entry.meta) {
            self.error(&e);
            return;
        }
        self.invalidate();
        self.selected.set(i);
        self.request_neighbors(i);
        self.message.set_visible(false);
        self.carousel.select(i, animate);
        self.count.set_label(&format!("{:02} / {:02}", i + 1, entries.len()));
        let title = non_empty(&entry.meta.title).unwrap_or(&entry.name);
        self.carousel.update_property(&[gtk::accessible::Property::Label(title)]);
        self.layout(&output, entry);
        self.show_live(entry, &output);
        let Some(path) = entry.path.clone() else {
            self.shown.take();
            self.wallpaper.set_opacity(0.);
            return;
        };
        if self.shown.borrow().as_ref() == Some(&path) && self.sharp.get() {
            return;
        }
        self.sharp.set(false);
        if let Some(texture) = entry.picture.paintable() {
            self.display(&path, &texture, false);
        }
        let generation = self.generation.get();
        let w = (output.geometry().width() * output.scale_factor()).clamp(1280, 2880);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if animate {
                glib::timeout_future(Duration::from_millis(65)).await;
            }
            if weak.upgrade().is_none_or(|p| p.generation.get() != generation) {
                return;
            }
            let file = path.clone();
            let start = std::time::Instant::now();
            let decoded = gio::spawn_blocking(move || thumbs::backdrop(&file, w)).await.ok().flatten();
            if let Some(picker) = weak.upgrade()
                && picker.generation.get() == generation
                && let Some(decoded) = decoded
            {
                log::debug!("styles: {w}px preview decoded in {:?}", start.elapsed());
                picker.display(&path, &decoded.texture(), true);
            }
        });
    }

    fn show_live(self: &Rc<Self>, entry: &Entry, output: &gdk::Monitor) {
        if !entry.animated() {
            return;
        }
        // Let key repeats pass before allocating media or animated layers.
        let epoch = self.generation.get();
        let (weak, output) = (Rc::downgrade(self), output.clone());
        glib::timeout_add_local_once(Duration::from_millis(105), move || {
            let Some(picker) = weak.upgrade().filter(|p| p.generation.get() == epoch) else { return };
            let entries = picker.entries.borrow();
            let Some(e) = entries.get(picker.selected.get()) else { return };
            let widget = if let Some(dir) = e.meta.sheets.as_deref().filter(|_| e.meta.live()) {
                paper::preview(&picker.shell, &output, dir, &e.name)
            } else if let Some(spec) = e.meta.scene.as_ref().filter(|_| e.meta.live()) {
                scene::preview(spec)
            } else if let Some(path) = e.path.as_deref().filter(|p| frequency::matches(p)) {
                let art = frequency::preview(&picker.shell, path, gtk::ContentFit::Cover);
                if e.meta.snow || e.meta.bokeh || e.meta.garland {
                    let layers = gtk::Overlay::builder().child(&art).build();
                    layers.add_overlay(&winter::preview(&e.meta));
                    layers.upcast()
                } else {
                    art
                }
            } else {
                winter::preview(&e.meta)
            };
            // A large JPEG may still be decoding during key repeats.
            // Never draw its lights over the previous selection.
            picker.live.set_visible(!e.responsive() || *picker.shown.borrow() == e.path);
            picker.live.set_child(Some(&widget));
        });
    }

    fn thumbnail(&self, path: &Path, texture: &gdk::Texture) {
        for (i, entry) in self.entries.borrow().iter().enumerate() {
            if entry.path.as_deref() != Some(path) {
                continue;
            }
            entry.picture.set_paintable(Some(texture));
            if self.selected.get() == i && !self.sharp.get() {
                self.display(path, texture, false);
            }
        }
    }

    fn display(&self, path: &Path, image: &impl IsA<gdk::Paintable>, sharp: bool) {
        let same = self.shown.borrow().as_deref() == Some(path);
        let current = self.wallpaper.visible_child_name().unwrap_or_default();
        let slot = if (current == "one") == same { "one" } else { "two" };
        if let Some(pic) = self.wallpaper.child_by_name(slot).and_downcast::<gtk::Picture>() {
            crate::features::power::set_class(&pic, "yamato-paper", path.to_string_lossy().ends_with(".far.png"));
            pic.set_paintable(Some(image));
            self.wallpaper.set_opacity(1.);
            self.wallpaper.set_visible_child_name(slot);
            self.shown.replace(Some(path.to_owned()));
            self.sharp.set(sharp);
            self.live.set_visible(true);
        }
    }

    fn layout(&self, output: &gdk::Monitor, entry: &Entry) {
        let meta = &entry.meta;
        let layout = meta.layout();
        let key = Arrangement { layout, desk: meta.show_desktop(), cat: meta.cat };
        let mut layouts = self.layouts.borrow_mut();
        if !layouts.iter().any(|(kind, _)| *kind == key) {
            let view = gtk::Overlay::new();
            let bar = Bar::content(&self.shell, output, layout);
            if layout == Layout::Rail {
                bar.set_halign(gtk::Align::Start);
            } else {
                bar.set_valign(gtk::Align::Start);
            }
            view.add_overlay(&bar);
            if key.desk {
                let desktop = rail::desktop_content(&self.shell, layout);
                if layout != Layout::Rail
                    && let Some(path) = entry.path.clone()
                {
                    crate::features::miku::contrast(&desktop, output.geometry(), path, Rc::new(Cell::new(0)));
                }
                let width = output.geometry().width();
                let position = entry.path.as_deref()
                    .filter(|_| layout == Layout::Split)
                    .and_then(|p| crate::features::miku::position(output.geometry(), p));
                let dock = gtk::Fixed::builder().halign(gtk::Align::Start)
                    .valign(if position.is_some() { gtk::Align::Start } else { gtk::Align::Center })
                    .margin_top(position.map_or(0, |(_, y)| y)).build();
                if width < 1700 {
                    dock.add_css_class("narrow");
                }
                dock.put(&desktop, 0., 0.);
                view.add_overlay(&dock);
                let strip = self.carousel.width_request();
                let weak = dock.downgrade();
                let align = move |controls: &gtk::Box| {
                    let Some(dock) = weak.upgrade() else { return };
                    let Some(child) = dock.first_child() else { return };
                    let (left, scale) = desk_fit(width, strip, layout, !controls.can_target());
                    let x = position.map_or(left, |(x, _)| if controls.can_target() { x.min(left) } else { x });
                    dock.set_margin_start(x);
                    dock.set_visible(scale >= 0.48);
                    dock.set_child_transform(&child, Some(&gtk::gsk::Transform::new().scale(scale, scale)));
                };
                align(&self.controls);
                let id = self.controls.connect_can_target_notify(align);
                let (signal, menu) = (RefCell::new(Some(id)), self.controls.downgrade());
                dock.connect_destroy(move |_| {
                    if let (Some(id), Some(menu)) = (signal.take(), menu.upgrade()) {
                        menu.disconnect(id);
                    }
                });
            }
            self.stage.add_overlay(&view);
            layouts.push((key, view));
        }
        for (kind, view) in layouts.iter() {
            view.set_visible(*kind == key);
            if !kind.layout.has_desktop() && *kind == key {
                set_emblem(view.upcast_ref(), &meta.emblem);
            }
        }
    }
}

fn carousel_width(width: i32) -> i32 {
    (width * 49 / 100).clamp(548, 1056).min(width - 36)
}

/// Fit to the clear area on the left of the carousel. Holding Space restores
/// the exact desktop geometry, even on a very small display.
fn desk_fit(width: i32, strip: i32, layout: Layout, peek: bool) -> (i32, f32) {
    let normal = rail::margin(width, layout);
    if peek {
        return (normal, 1.);
    }
    let inset = if layout == Layout::Rail { 78 } else { 12 };
    let size = if width < 1700 { 390 } else { 484 };
    let limit = (width - strip) / 2 - 18;
    let margin = normal.min(limit - size).max(inset);
    (margin, ((limit - margin) as f32 / size as f32).clamp(0., 1.))
}

fn set_emblem(widget: &gtk::Widget, emblem: &str) -> bool {
    if widget.has_css_class("style-emblem")
        && let Some(label) = widget.downcast_ref::<gtk::Label>()
    {
        label.set_label(non_empty(emblem).unwrap_or(DEFAULT_EMBLEM));
        return true;
    }
    std::iter::successors(widget.first_child(), |w| w.next_sibling()).any(|w| set_emblem(&w, emblem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_screens_leave_room_for_the_carousel() {
        for w in [800, 1024, 1366, 1536, 1920, 2560] {
            for layout in [Layout::Rail, Layout::Split] {
                let strip = carousel_width(w);
                let (x, scale) = desk_fit(w, strip, layout, false);
                let size = if w < 1700 { 390. } else { 484. };
                assert!(x as f32 + size * scale <= ((w - strip) / 2) as f32);
                assert_eq!(desk_fit(w, strip, layout, true), (rail::margin(w, layout), 1.));
            }
        }
    }

    #[test]
    fn navigation_wraps_and_handles_missing_styles() {
        assert_eq!(next_index(0, -1, 11), Some(10));
        assert_eq!(next_index(10, 1, 11), Some(0));
        assert_eq!(next_index(0, -37, 11), Some(7));
        assert_eq!(next_index(0, 3, 1), Some(0));
        assert_eq!(next_index(0, 1, 0), None);
    }
}
