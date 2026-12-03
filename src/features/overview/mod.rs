//! The "overview" panel, as quickshell ii's: a search pill at the top ("Search,
//! calculate or run", Google Lens and music recognition buttons) over the 5×2
//! workspace grid, which gives way to the results while there is text. The
//! prefixes and results follow ii's LauncherSearch (see `search`); the keys follow
//! ii too: typing goes to the search, Up/Down pick a result, Enter runs it, Tab
//! completes its name, Shift+Delete drops a clipboard entry, Esc closes. While the
//! search is empty the arrows pick a workspace in the grid and Enter goes there
//! (ii switches at once on Left/Right, which leaves no way to choose).
//!
//! `overview search ;` and `overview search :` open straight into the clipboard
//! and the emoji list (Super+V, Super+.) and close again when repeated, like ii's
//! toggleClipboard / toggleEmojis.

mod grid;
mod search;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::{gdk, gio, glib, pango, prelude::*};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features::ii_bar::SuperNumbers;
use crate::global_shortcuts;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;
use search::{Icon, Item, Run};

/// Search field width while empty and while typing (ii's searchWidthCollapsed / searchWidth).
const WIDTH_COLLAPSED: f64 = 210.0;
const WIDTH_TYPING: f64 = 360.0;
/// ii's nonAppResultDelay before `qalc` runs.
const MATH_DELAY: Duration = Duration::from_millis(30);
/// Rows built per query; ii shows them all, which with a long clipboard history is slow in GTK.
const MAX_ROWS: usize = 100;
/// App icons in the results, px.
const ICON_SIZE: i32 = 35;
/// The `kind` of the calculator's row (search::query).
const MATH_KIND: &str = "Math result";
/// Rows built before the first paint; the rest follow, a batch per frame, so a long
/// clipboard history opens and filters without waiting for all of them.
const FIRST_ROWS: usize = 12;
const ROWS_PER_FRAME: usize = 8;
/// The rows past the first screen wait for this long a pause in the typing.
const APPEND_DELAY: Duration = Duration::from_millis(350);
const IMAGE_MAX_HEIGHT: f64 = 140.0;
const IMAGE_MAX_WIDTH: f64 = 420.0;

thread_local! {
    static CURRENT: RefCell<Weak<State>> = RefCell::default();
    /// Text to open with, set by `overview search <prefix>` before the panel opens.
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
}

struct State {
    shell: Shell,
    panel: Panel,
    entry: gtk::Entry,
    icon: gtk::Label,
    sep: gtk::Box,
    scroller: gtk::ScrolledWindow,
    list: gtk::ListBox,
    grid: Rc<grid::Grid>,
    grid_slot: gtk::Box,
    music: gtk::Button,
    probe: gtk::Label,
    width: Anim,
    items: RefCell<Vec<Item>>,
    apps: RefCell<Vec<search::App>>,
    emojis: Vec<&'static str>,
    clips: RefCell<Vec<String>>,
    clips_loaded: Cell<bool>,
    /// What is on the clipboard now, for the check mark on its history entry.
    clipboard: RefCell<String>,
    images: RefCell<HashMap<String, gdk::Texture>>,
    /// App icons by name and scale, decoded once: a GtkImage given a GIcon looks
    /// the icon up and decodes it again for every row of every search.
    icons: RefCell<HashMap<String, gtk::IconPaintable>>,
    math: RefCell<String>,
    math_timer: RefCell<Option<glib::SourceId>>,
    math_gen: Cell<u64>,
    /// Bumped by every render, so rows still pending from an older one stop.
    render_gen: Cell<u64>,
    scripts: RefCell<Vec<(String, String)>>,
    songrec: RefCell<Option<gio::Subprocess>>,
    /// Opened into a prefix (ii's dontAutoCancelSearch): the same command closes it.
    keep_query: Cell<bool>,
}

pub fn init(shell: &Shell) {
    shell.register_panel("overview", build);
    shell.register_command(
        "overview",
        "[toggle|workspaces|search [prefix]]  ii overview; `search ;` clipboard, `search :` emoji",
        |shell, args| {
            let current = CURRENT.with(|c| c.borrow().upgrade()).filter(|s| s.panel.is_open());
            match args.first().map(String::as_str).unwrap_or("toggle") {
                "toggle" | "workspaces" => shell.toggle_panel("overview")?,
                "search" => {
                    let prefix = args.get(1).cloned().unwrap_or_default();
                    match current {
                        Some(s) if s.keep_query.get() => s.panel.close(),
                        Some(s) => s.preset(&prefix, false),
                        None => {
                            PENDING.with(|p| p.replace(Some(prefix)));
                            shell.open_panel("overview")?;
                        }
                    }
                }
                other => return Err(format!("unknown `overview {other}`, try toggle|workspaces|search [prefix]")),
            }
            Ok(String::new())
        },
    );

    // ii's searchToggleRelease: a Super tap toggles the overview on release, unless
    // a key or a click came while Super was held (the Interrupt binds).
    let might_trigger = Rc::new(Cell::new(true));
    let (s, might) = (shell.clone(), might_trigger.clone());
    global_shortcuts::register("overviewToggleRelease", "Toggles the overview on release", move |pressed| {
        if pressed {
            might.set(true);
        } else if might.replace(true) {
            let _ = s.toggle_panel("overview");
        }
    });
    let s = shell.clone();
    global_shortcuts::register(
        "overviewToggleReleaseInterrupt",
        "Keeps the Super release from toggling the overview",
        move |pressed| {
            if pressed {
                might_trigger.set(false);
                if let Some(numbers) = s.get::<SuperNumbers>() {
                    numbers.interrupt();
                }
            }
        },
    );
}

fn build(shell: &Shell) -> Panel {
    let icon = util::icon("search");
    icon.add_css_class("ov-search-icon");
    icon.set_valign(gtk::Align::Center);
    let entry = gtk::Entry::builder()
        .placeholder_text("Search, calculate or run")
        .css_classes(["ov-entry"])
        .valign(gtk::Align::Center)
        .build();
    entry.set_width_request(WIDTH_COLLAPSED as i32);
    let lens = icon_button("image_search", "Google Lens");
    let music = icon_button("music_cast", "Recognize music");
    let bar = gtk::Box::builder().css_classes(["ov-bar"]).spacing(6).build();
    bar.append(&icon);
    bar.append(&entry);
    bar.append(&lens);
    bar.append(&music);

    let sep = gtk::Box::builder().css_classes(["ov-sep"]).visible(false).build();
    let list = gtk::ListBox::builder()
        .css_classes(["ov-results"])
        .selection_mode(gtk::SelectionMode::Single)
        .focusable(false)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(600)
        .css_classes(["ov-scroll"])
        .child(&list)
        .visible(false)
        .focusable(false)
        .build();
    // Its CSS colour is what matched letters are drawn in.
    let probe = gtk::Label::builder().css_classes(["ov-highlight"]).visible(false).build();
    let search_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["ov-search"])
        .halign(gtk::Align::Center)
        // The list and its "more below" band end at the pill's rounded corners.
        .overflow(gtk::Overflow::Hidden)
        .build();
    search_box.append(&bar);
    search_box.append(&sep);
    search_box.append(&scroller);
    search_box.append(&probe);

    let s = shell.clone();
    let held = Rc::new(std::cell::OnceCell::<Panel>::new());
    let h = held.clone();
    let grid = grid::Grid::new(
        shell,
        move || {
            let _ = s.close_panel("overview");
        },
        move |on| {
            if let Some(panel) = h.get() {
                panel.hold(on);
            }
        },
    );
    let grid_slot = gtk::Box::builder().halign(gtk::Align::Center).build();
    grid_slot.append(&grid.root);

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["ov-root"])
        .halign(gtk::Align::Center)
        .build();
    root.append(&search_box);
    root.append(&grid_slot);
    let panel = Panel::new(shell, "overview", Placement::TopCenter, Reveal::Down, &root);
    let _ = held.set(panel.clone());

    let state = Rc::new(State {
        shell: shell.clone(),
        panel: panel.clone(),
        width: Anim::new(&entry, WIDTH_COLLAPSED, Motion::Panel).with_epsilon(0.5),
        entry: entry.clone(),
        icon,
        sep,
        scroller,
        list: list.clone(),
        grid,
        grid_slot,
        music: music.clone(),
        probe,
        items: RefCell::default(),
        apps: RefCell::default(),
        emojis: search::emojis(),
        clips: RefCell::default(),
        clips_loaded: Cell::new(false),
        clipboard: RefCell::default(),
        images: RefCell::default(),
        icons: RefCell::default(),
        math: RefCell::default(),
        math_timer: RefCell::default(),
        math_gen: Cell::new(0),
        render_gen: Cell::new(0),
        scripts: RefCell::default(),
        songrec: RefCell::default(),
        keep_query: Cell::new(false),
    });
    // Another icon theme: the cached icons are the old one's.
    let weak = Rc::downgrade(&state);
    gtk::IconTheme::for_display(&state.list.display()).connect_changed(move |_| {
        if let Some(state) = weak.upgrade() {
            state.icons.borrow_mut().clear();
        }
    });
    CURRENT.with(|c| c.replace(Rc::downgrade(&state)));

    let e = entry.downgrade();
    state.width.connect_update(move |v| {
        if let Some(e) = e.upgrade() {
            e.set_width_request(v.round() as i32);
        }
    });

    let s = state.clone();
    panel.connect_opened(move || s.opened());
    let s = state.clone();
    panel.connect_closed(move || {
        s.keep_query.set(false);
        s.grid.set_open(false);
        s.images.borrow_mut().clear();
    });

    let s = Rc::downgrade(&state);
    entry.connect_changed(move |_| {
        if let Some(s) = s.upgrade() {
            s.changed();
        }
    });
    let s = Rc::downgrade(&state);
    list.connect_row_activated(move |_, row| {
        if let Some(s) = s.upgrade() {
            s.activate(row.index());
        }
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s = Rc::downgrade(&state);
    keys.connect_key_pressed(move |_, key, _, mods| match s.upgrade() {
        Some(s) if s.panel.is_open() => s.key(key, mods),
        _ => glib::Propagation::Proceed,
    });
    panel.window().add_controller(keys);

    let s = Rc::downgrade(&state);
    lens.connect_clicked(move |_| {
        let Some(s) = s.upgrade() else { return };
        s.panel.close();
        // After the panel is gone, so it is not in the picture.
        glib::timeout_add_local_once(Duration::from_millis(300), || util::spawn_argv(&["yamato-lens"]));
    });
    let s = Rc::downgrade(&state);
    music.connect_clicked(move |_| {
        if let Some(s) = s.upgrade() {
            s.toggle_songrec();
        }
    });
    panel
}

impl State {
    fn opened(self: &Rc<Self>) {
        self.apps.replace(search::apps());
        self.scripts.replace(user_scripts());
        self.clips_loaded.set(false);
        self.read_clipboard();
        self.grid.set_open(true);
        match PENDING.with(|p| p.take()) {
            Some(text) => self.preset(&text, true),
            None => {
                self.keep_query.set(false);
                self.entry.set_text("");
            }
        }
        // `changed` does not run for an entry that stays empty.
        self.changed();
        self.entry.grab_focus();
        self.entry.set_position(-1);
    }

    /// Opens into `text` (a prefix), as ii's toggleClipboard / toggleEmojis do.
    fn preset(self: &Rc<Self>, text: &str, jump: bool) {
        self.keep_query.set(true);
        self.entry.set_text(text);
        self.entry.set_position(-1);
        if jump {
            let w = if text.is_empty() { WIDTH_COLLAPSED } else { WIDTH_TYPING };
            self.width.jump(w);
            self.entry.set_width_request(w as i32);
        }
    }

    fn text(&self) -> String {
        self.entry.text().to_string()
    }

    fn changed(self: &Rc<Self>) {
        let text = self.text();
        self.width.animate_to(if text.is_empty() { WIDTH_COLLAPSED } else { WIDTH_TYPING });
        self.icon.set_label(prefix_icon(&text));
        self.grid_slot.set_visible(text.is_empty());
        if text.starts_with(search::CLIPBOARD) && !self.clips_loaded.replace(true) {
            self.load_clips();
        }
        if search::wants_math(&text) {
            self.schedule_math(&text);
        }
        self.render(0);
    }

    fn query(&self, text: &str) -> Vec<Item> {
        let apps = self.apps.borrow();
        let clips = self.clips.borrow();
        let math = self.math.borrow();
        let scripts = self.scripts.borrow();
        let src = search::Sources { apps: &apps, clips: &clips, emojis: &self.emojis, math: &math, scripts: &scripts };
        search::query(text, &src)
    }

    /// A new math result is one row: the list around it, and its icons, stay.
    fn render_math(self: &Rc<Self>) {
        let text = self.text();
        let items = self.query(&text);
        let math = |items: &[Item]| items.iter().position(|i| i.kind == MATH_KIND);
        let at = math(&items).filter(|at| *at < MAX_ROWS);
        let same = at.is_some() && at == math(&self.items.borrow()) && items.len() == self.items.borrow().len();
        let Some(at) = at.filter(|_| same) else { return self.render(self.selected()) };
        let selected = self.selected();
        // A row not built yet is built from the new items when its turn comes.
        if let Some(old) = self.list.row_at_index(at as i32) {
            let highlight = search::clean_any_prefix(&text).to_owned();
            let row = self.row(&items[at], &highlight, &hex(&self.probe.color()));
            self.list.remove(&old);
            self.list.insert(&row, at as i32);
        }
        self.items.replace(items);
        self.select(selected);
    }

    fn render(self: &Rc<Self>, select: usize) {
        let text = self.text();
        let items = self.query(&text);
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let shown = !text.is_empty();
        self.sep.set_visible(shown);
        self.scroller.set_visible(shown);
        let highlight = search::clean_any_prefix(&text).to_owned();
        let color = hex(&self.probe.color());
        let total = items.len().min(MAX_ROWS);
        for item in items.iter().take(FIRST_ROWS.min(total)) {
            let row = self.row(item, &highlight, &color);
            self.list.append(&row);
        }
        let generation = self.render_gen.get() + 1;
        self.render_gen.set(generation);
        if total > FIRST_ROWS {
            self.append_later(generation, FIRST_ROWS, highlight, color);
        }
        self.items.replace(items);
        self.select(select);
    }

    /// Appends the rows from `next` on, a batch per frame, once typing has paused:
    /// a hundred rows cost tens of milliseconds to style and lay out, which while
    /// the pill is still growing, or the next letter is on its way, shows as a
    /// stutter. Another render in the meantime drops them.
    fn append_later(self: &Rc<Self>, generation: u64, next: usize, highlight: String, color: String) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(APPEND_DELAY, move || {
            let Some(s) = weak.upgrade().filter(|s| s.render_gen.get() == generation) else { return };
            s.append_rows(generation, next, highlight, color);
        });
    }

    fn append_rows(self: &Rc<Self>, generation: u64, next: usize, highlight: String, color: String) {
        let weak = Rc::downgrade(self);
        let next = Cell::new(next);
        self.list.add_tick_callback(move |_, _| {
            let Some(s) = weak.upgrade() else { return glib::ControlFlow::Break };
            if s.render_gen.get() != generation {
                return glib::ControlFlow::Break;
            }
            let items = s.items.borrow();
            let total = items.len().min(MAX_ROWS);
            let (from, end) = (next.get().min(total), (next.get() + ROWS_PER_FRAME).min(total));
            for item in &items[from..end] {
                let row = s.row(item, &highlight, &color);
                s.list.append(&row);
            }
            next.set(end);
            if end < total { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    fn row(self: &Rc<Self>, item: &Item, query: &str, color: &str) -> gtk::ListBoxRow {
        let body = gtk::Box::builder().css_classes(["ov-item-box"]).spacing(10).build();
        match &item.icon {
            Icon::None => {}
            Icon::System(gicon) => {
                let image = gtk::Image::builder().pixel_size(ICON_SIZE).css_classes(["ov-item-icon"]).build();
                match self.app_icon(gicon) {
                    Some(paintable) => image.set_paintable(Some(&paintable)),
                    None => image.set_from_gicon(gicon),
                }
                body.append(&image)
            }
            Icon::Material(name) => {
                let l = util::icon(name);
                l.add_css_class("ov-item-symbol");
                body.append(&l);
            }
            Icon::Text(t) => body.append(&gtk::Label::builder().label(t).css_classes(["ov-item-emoji"]).build()),
        }

        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        if !item.kind.is_empty() && item.kind != "App" {
            text.append(&label(&item.kind, &["ov-item-type"]));
        }
        let line = gtk::Box::builder().spacing(4).build();
        if item.clip.is_some() && !item.name.is_empty() && *self.clipboard.borrow() == item.name {
            let check = util::icon("check");
            check.add_css_class("ov-check");
            check.set_valign(gtk::Align::Center);
            line.append(&check);
        }
        let name = label("", &["ov-item-name"]);
        name.set_hexpand(true);
        name.set_ellipsize(pango::EllipsizeMode::End);
        if item.mono {
            name.add_css_class("mono");
            name.set_text(&item.name);
        } else {
            name.set_markup(&search::highlight(&item.name, query, color));
        }
        line.append(&name);
        text.append(&line);
        if let Some(clip) = item.clip.as_ref().filter(|c| search::is_image(c)) {
            text.append(&self.clip_image(clip));
        }
        body.append(&text);

        if !item.verb.is_empty() {
            let verb = label(&item.verb, &["ov-verb"]);
            verb.set_valign(gtk::Align::Center);
            body.append(&verb);
        }
        if !item.actions.is_empty() {
            let actions = gtk::Box::builder().spacing(4).valign(gtk::Align::Start).css_classes(["ov-item-actions"]).build();
            for sub in &item.actions {
                let b = gtk::Button::builder().css_classes(["ov-action"]).tooltip_text(&sub.name).focusable(false).build();
                if let Icon::Material(n) = sub.icon {
                    b.set_child(Some(&util::icon(n)));
                }
                let run = sub.run.clone();
                let s = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(s) = s.upgrade() {
                        s.execute(&run);
                    }
                });
                actions.append(&b);
            }
            body.append(&actions);
        }
        gtk::ListBoxRow::builder().css_classes(["ov-item"]).focusable(false).child(&body).build()
    }

    fn app_icon(&self, gicon: &gio::Icon) -> Option<gtk::IconPaintable> {
        let scale = self.list.scale_factor();
        let key = format!("{}@{scale}", IconExt::to_string(gicon)?);
        let mut icons = self.icons.borrow_mut();
        if let Some(icon) = icons.get(&key) {
            return Some(icon.clone());
        }
        let theme = gtk::IconTheme::for_display(&self.list.display());
        // Preload: decoded on a thread, not in the frame that first shows the row.
        let icon =
            theme.lookup_by_gicon(gicon, ICON_SIZE, scale, gtk::TextDirection::None, gtk::IconLookupFlags::PRELOAD);
        icons.insert(key, icon.clone());
        Some(icon)
    }

    fn clip_image(self: &Rc<Self>, line: &str) -> gtk::Picture {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .halign(gtk::Align::Start)
            .css_classes(["ov-clip-image"])
            .build();
        if let Some(texture) = self.images.borrow().get(line) {
            size_image(&picture, texture);
            return picture;
        }
        let Ok(proc) = gio::Subprocess::newv(
            &["cliphist".as_ref(), "decode".as_ref()],
            gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        ) else {
            return picture;
        };
        let (weak, p, line) = (Rc::downgrade(self), picture.downgrade(), line.to_owned());
        glib::spawn_future_local(async move {
            let input = glib::Bytes::from(line.as_bytes());
            let Ok((Some(bytes), _)) = proc.communicate_future(Some(&input)).await else { return };
            let Ok(texture) = gdk::Texture::from_bytes(&bytes) else { return };
            if let Some(p) = p.upgrade() {
                size_image(&p, &texture);
            }
            if let Some(s) = weak.upgrade() {
                s.images.borrow_mut().insert(line, texture);
            }
        });
        picture
    }

    fn select(&self, index: usize) {
        let Some(row) = self.list.row_at_index(index as i32) else { return };
        self.list.select_row(Some(&row));
        // Scroll it into view without taking the focus from the entry.
        let adj = self.scroller.vadjustment();
        if let Some(b) = row.compute_bounds(&self.list) {
            let (top, bottom) = (b.y() as f64, (b.y() + b.height()) as f64);
            if top < adj.value() {
                adj.set_value(top);
            } else if bottom > adj.value() + adj.page_size() {
                adj.set_value(bottom - adj.page_size());
            }
        }
    }

    fn selected(&self) -> usize {
        self.list.selected_row().map(|r| r.index().max(0) as usize).unwrap_or(0)
    }

    fn key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        let empty = self.entry.text().is_empty();
        let rows = self.items.borrow().len().min(MAX_ROWS);
        match key {
            gdk::Key::Left | gdk::Key::KP_Left if empty => self.grid.move_cursor(-1, 0),
            gdk::Key::Right | gdk::Key::KP_Right if empty => self.grid.move_cursor(1, 0),
            gdk::Key::Up | gdk::Key::KP_Up if empty => self.grid.move_cursor(0, -1),
            gdk::Key::Down | gdk::Key::KP_Down if empty => self.grid.move_cursor(0, 1),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter if empty && self.grid.activate_cursor() => {}
            gdk::Key::Down | gdk::Key::KP_Down if rows > 0 => {
                self.select((self.selected() + 1).min(rows - 1));
            }
            gdk::Key::Up | gdk::Key::KP_Up if rows > 0 => {
                self.select(self.selected().saturating_sub(1));
            }
            gdk::Key::Page_Down if rows > 0 => self.select((self.selected() + 8).min(rows - 1)),
            gdk::Key::Page_Up if rows > 0 => self.select(self.selected().saturating_sub(8)),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                if rows > 0 {
                    self.activate(self.selected() as i32);
                }
            }
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                let name = self.items.borrow().get(self.selected()).map(|i| i.name.clone());
                if let Some(name) = name {
                    self.entry.set_text(&name);
                    self.entry.set_position(-1);
                }
            }
            gdk::Key::Delete | gdk::Key::KP_Delete if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                let clip = self.items.borrow().get(self.selected()).and_then(|i| i.clip.clone());
                match clip {
                    Some(line) => self.execute(&Run::ClipDelete(line)),
                    None => return glib::Propagation::Proceed,
                }
            }
            _ => {
                // Typing goes to the search wherever the focus is.
                if !self.entry.has_focus()
                    && let Some(c) = key.to_unicode().filter(|c| !c.is_control())
                    && !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK)
                {
                    self.entry.grab_focus();
                    let mut pos = self.entry.text().chars().count() as i32;
                    self.entry.insert_text(&c.to_string(), &mut pos);
                    self.entry.set_position(-1);
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
        }
        glib::Propagation::Stop
    }

    fn activate(self: &Rc<Self>, index: i32) {
        let Some(item) = self.items.borrow().get(index.max(0) as usize).cloned() else { return };
        self.execute(&item.run);
    }

    fn execute(self: &Rc<Self>, run: &Run) {
        let launch_ctx = || gdk::Display::default().map(|d| d.app_launch_context());
        match run {
            Run::App(info, terminal) => {
                if *terminal {
                    let cmd = info.commandline().map(|c| search::strip_field_codes(&c.to_string_lossy())).unwrap_or_default();
                    util::spawn(&format!("{} -e '{}'", search::TERMINAL, cmd.replace('\'', r"'\''")));
                } else if let Err(e) = info.launch(&[], launch_ctx().as_ref()) {
                    log::warn!("overview: launch {}: {e}", info.name());
                }
            }
            Run::Copy(text) => util::spawn_argv(&["wl-copy", "--", text]),
            Run::Clip(line) => {
                util::spawn_argv(&["sh", "-c", r#"printf '%s' "$1" | cliphist decode | wl-copy"#, "sh", line]);
            }
            Run::ClipDelete(line) => {
                let index = self.selected();
                let line = line.clone();
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let Ok(proc) = gio::Subprocess::newv(
                        &["cliphist".as_ref(), "delete".as_ref()],
                        gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
                    ) else {
                        return;
                    };
                    let input = glib::Bytes::from(line.as_bytes());
                    let _ = proc.communicate_future(Some(&input)).await;
                    if let Some(s) = weak.upgrade() {
                        s.clips.borrow_mut().retain(|l| *l != line);
                        s.render(index);
                    }
                });
                return;
            }
            Run::Shell(cmd) => util::spawn_argv(&["bash", "-c", cmd]),
            Run::Url(url) => {
                let uri = glib::Uri::escape_string(url, Some("!$&'()*+,;=:@/?#%"), false);
                if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, launch_ctx().as_ref()) {
                    log::warn!("overview: open {uri}: {e}");
                }
            }
            Run::Action(action, args) => self.run_action(action, args),
            Run::Script(path, args) => {
                let mut argv = vec![path.as_str()];
                argv.extend(args.split(' ').filter(|a| !a.is_empty()));
                util::spawn_argv(&argv);
            }
        }
        self.panel.close();
    }

    fn run_action(&self, action: &str, args: &str) {
        let ii = config_home().join("quickshell/ii/scripts/colors");
        let switchwall = ii.join("switchwall.sh").to_string_lossy().into_owned();
        match action {
            "accentcolor" => {
                let mut argv = vec![switchwall.as_str(), "--noswitch", "--color"];
                if !args.is_empty() {
                    argv.push(args);
                }
                util::spawn_argv(&argv);
            }
            "dark" | "light" => util::spawn_argv(&[&switchwall, "--mode", action, "--noswitch"]),
            "konachanwallpaper" => {
                util::spawn_argv(&[&ii.join("random/random_konachan_wall.sh").to_string_lossy()]);
            }
            "todo" => {
                let argv = ["todo".to_owned(), "add".to_owned(), args.to_owned()];
                if let Err(e) = self.shell.run_command(&argv) {
                    self.shell.notify("Todo", &e);
                }
            }
            "wallpaper" => {
                if let Err(e) = self.shell.open_panel("wallpaper") {
                    log::warn!("overview: {e}");
                }
            }
            "wipeclipboard" => util::spawn_argv(&["cliphist", "wipe"]),
            _ => {}
        }
    }

    fn load_clips(self: &Rc<Self>) {
        let Ok(proc) = gio::Subprocess::newv(
            &["cliphist".as_ref(), "list".as_ref()],
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        ) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok((Some(out), _)) = proc.communicate_future(None).await else { return };
            let Some(s) = weak.upgrade() else { return };
            let text = String::from_utf8_lossy(&out);
            s.clips.replace(text.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect());
            if s.text().starts_with(search::CLIPBOARD) {
                s.render(s.selected());
            }
        });
    }

    fn read_clipboard(self: &Rc<Self>) {
        let Some(display) = gdk::Display::default() else { return };
        let clipboard = display.clipboard();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let text = clipboard.read_text_future().await.ok().flatten().map(|t| t.to_string()).unwrap_or_default();
            let Some(s) = weak.upgrade() else { return };
            let changed = *s.clipboard.borrow() != text;
            s.clipboard.replace(text);
            if changed && s.text().starts_with(search::CLIPBOARD) {
                s.render(s.selected());
            }
        });
    }

    fn schedule_math(self: &Rc<Self>, text: &str) {
        if let Some(id) = self.math_timer.take() {
            id.remove();
        }
        let generation = self.math_gen.get() + 1;
        self.math_gen.set(generation);
        let expr = search::math_expression(text).to_owned();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(MATH_DELAY, move || {
            let Some(s) = weak.upgrade() else { return };
            s.math_timer.take();
            let Ok(proc) = gio::Subprocess::newv(
                &["qalc".as_ref(), "-t".as_ref(), expr.as_ref()],
                gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
            ) else {
                return;
            };
            let weak = Rc::downgrade(&s);
            glib::spawn_future_local(async move {
                let Ok((Some(out), _)) = proc.communicate_future(None).await else { return };
                let Some(s) = weak.upgrade().filter(|s| s.math_gen.get() == generation) else { return };
                let out = String::from_utf8_lossy(&out);
                let result = out.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned();
                if *s.math.borrow() != result {
                    s.math.replace(result);
                    s.render_math();
                }
            });
        });
        self.math_timer.replace(Some(id));
    }

    fn toggle_songrec(self: &Rc<Self>) {
        if let Some(proc) = self.songrec.take() {
            proc.send_signal(15);
            self.music.remove_css_class("toggled");
            return;
        }
        let proc = match gio::Subprocess::newv(&["yamato-songrec".as_ref()], gio::SubprocessFlags::NONE) {
            Ok(p) => p,
            Err(e) => {
                self.shell.notify("Couldn't recognize music", &format!("yamato-songrec: {e}"));
                return;
            }
        };
        self.music.add_css_class("toggled");
        self.songrec.replace(Some(proc.clone()));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let _ = proc.wait_future().await;
            let Some(s) = weak.upgrade() else { return };
            let same = s.songrec.borrow().as_ref().is_some_and(|p| *p == proc);
            if same {
                s.songrec.take();
                s.music.remove_css_class("toggled");
            }
        });
    }
}

/// ii's search icon for the prefix the query starts with.
fn prefix_icon(text: &str) -> &'static str {
    match text.chars().next().map(String::from).as_deref() {
        Some(search::ACTION) => "settings_suggest",
        Some(search::APP) => "apps",
        Some(search::CLIPBOARD) => "content_paste_search",
        Some(search::EMOJIS) => "add_reaction",
        Some(search::MATH) => "calculate",
        Some(search::SHELL) => "terminal",
        Some(search::WEB) => "travel_explore",
        _ => "search",
    }
}

fn icon_button(name: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .css_classes(["ov-bar-button"])
        .child(&util::icon(name))
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .focusable(false)
        .build()
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(classes).build()
}

fn size_image(picture: &gtk::Picture, texture: &gdk::Texture) {
    let (w, h) = (texture.width() as f64, texture.height() as f64);
    let k = (IMAGE_MAX_HEIGHT / h).min(IMAGE_MAX_WIDTH / w).min(1.0);
    picture.set_size_request((w * k).round() as i32, (h * k).round() as i32);
    picture.set_paintable(Some(texture));
}

fn hex(c: &gdk::RGBA) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.red()), b(c.green()), b(c.blue()))
}

fn config_home() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(Into::into)
        .unwrap_or_else(|| glib::home_dir().join(".config"))
}

/// ii's user actions: executables in ~/.config/illogical-impulse/actions, by name.
fn user_scripts() -> Vec<(String, String)> {
    let Ok(dir) = std::fs::read_dir(config_home().join("illogical-impulse/actions")) else { return Vec::new() };
    let mut out: Vec<(String, String)> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p.to_string_lossy().into_owned())))
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_icons_match_ii() {
        assert_eq!(prefix_icon(";x"), "content_paste_search");
        assert_eq!(prefix_icon(":"), "add_reaction");
        assert_eq!(prefix_icon("firefox"), "search");
        assert_eq!(prefix_icon(""), "search");
    }

    #[test]
    fn field_codes_are_dropped() {
        assert_eq!(search::strip_field_codes("htop %F --tree"), "htop --tree");
    }
}
