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
mod launcher;
mod rates;
mod results;
mod search;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::{gdk, gdk_pixbuf, gio, glib, pango, prelude::*};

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
const FIRST_ROWS: usize = 16;
const ROWS_PER_FRAME: usize = 8;
/// The rows past the first screen wait for this long a pause in the typing.
const APPEND_DELAY: Duration = Duration::from_millis(350);
const IMAGE_MAX_HEIGHT: f64 = 140.0;
const IMAGE_MAX_WIDTH: f64 = 420.0;
const MAX_CACHED_ICONS: usize = 64;
const MAX_CACHED_IMAGES: usize = 24;

thread_local! {
    static CURRENT: RefCell<Weak<State>> = RefCell::default();
    /// Text to open with, set by `overview search <prefix>` before the panel opens.
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
    static WORKSPACES: Cell<bool> = const { Cell::new(false) };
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
    search_box: gtk::Box,
    results: results::Results,
    launcher: launcher::Launcher,
    desktops: Cell<bool>,
    music: gtk::Button,
    probe: gtk::Label,
    width: Anim,
    items: RefCell<Vec<Item>>,
    apps: RefCell<Vec<search::App>>,
    app_index: RefCell<HashMap<String, gio::Icon>>,
    apps_dirty: Cell<bool>,
    frecency: RefCell<HashMap<String, u32>>,
    emojis: OnceCell<Vec<&'static str>>,
    clips: RefCell<Vec<String>>,
    clips_loaded: Cell<bool>,
    clip_generation: Cell<u64>,
    clip_jobs: async_channel::Sender<(String, glib::WeakRef<gtk::Picture>)>,
    /// What is on the clipboard now, for the check mark on its history entry.
    clipboard: RefCell<String>,
    images: RefCell<HashMap<String, gdk::Texture>>,
    /// App icons by name and scale, decoded once: a GtkImage given a GIcon looks
    /// the icon up and decodes it again for every row of every search.
    icons: RefCell<HashMap<String, gtk::IconPaintable>>,
    math: RefCell<String>,
    rates: RefCell<Option<rates::Rates>>,
    rates_loading: Cell<bool>,
    rates_failed: Cell<bool>,
    math_timer: RefCell<Option<glib::SourceId>>,
    math_proc: RefCell<Option<gio::Subprocess>>,
    math_gen: Cell<u64>,
    append_timer: RefCell<Option<glib::SourceId>>,
    /// Bumped by every render and on close, so rows still pending stop.
    render_gen: Cell<u64>,
    /// Number of rows currently materialized in `self.list`.
    built_rows: Cell<usize>,
    render_highlight: RefCell<String>,
    render_color: RefCell<String>,
    scripts: RefCell<Vec<(String, String)>>,
    songrec: RefCell<Option<gio::Subprocess>>,
    /// Opened into a prefix (ii's dontAutoCancelSearch): repeating the same prefix closes it.
    keep_query: Cell<bool>,
    keep_prefix: RefCell<String>,
}

pub(crate) fn workspace_request(shell: &Shell) -> bool {
    !launcher::enabled(shell) || WORKSPACES.with(Cell::get)
}

pub fn init(shell: &Shell) {
    shell.register_panel("overview", build);
    shell.register_command(
        "overview",
        "[toggle|workspaces|search [prefix]]  ii overview; `search ;` clipboard, `search :` emoji, `search @` windows",
        |shell, args| {
            let current = CURRENT.with(|c| c.borrow().upgrade()).filter(|s| s.panel.is_open());
            match args.first().map(String::as_str).unwrap_or("toggle") {
                "workspaces" if launcher::enabled(shell) => {
                    if let Some(state) = current {
                        if state.desktops.get() && state.text().is_empty() {
                            state.panel.close();
                        } else {
                            state.desktops.set(true);
                            state.entry.set_text("");
                            state.changed();
                        }
                    } else {
                        WORKSPACES.with(|pending| pending.set(true));
                        shell.open_panel("overview")?;
                    }
                }
                "toggle" if current.as_ref().is_some_and(|s| s.desktops.get()) && launcher::enabled(shell) => {
                    let state = current.unwrap();
                    state.panel.close();
                    shell.open_panel("overview")?;
                }
                "toggle" | "workspaces" => shell.toggle_panel("overview")?,
                "search" => {
                    let prefix = args.get(1).cloned().unwrap_or_default();
                    match current {
                        Some(s) if s.keep_query.get() && *s.keep_prefix.borrow() == prefix => s.panel.close(),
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
        .placeholder_text(t!("Search and commands"))
        .hexpand(true)
        .css_classes(["ov-entry"])
        .valign(gtk::Align::Center)
        .build();
    entry.set_width_request(WIDTH_COLLAPSED as i32);
    let lens = icon_button("image_search", t!("Google Lens · the selected area will be sent to Google"));
    let music = icon_button("music_cast", t!("Recognize music"));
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
        .vexpand(true)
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
    let launcher = launcher::Launcher::new();
    root.append(&launcher.root);
    root.append(&grid_slot);
    let results = results::Results::new(&root, &bar);
    let panel = Panel::new(shell, "overview", Placement::TopCenter, Reveal::Down, &results);
    let _ = held.set(panel.clone());

    let (clip_jobs, jobs) = async_channel::unbounded();
    let initial_apps = search::apps();
    let initial_index = build_app_index(&initial_apps);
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
        search_box,
        results,
        launcher,
        desktops: Cell::new(false),
        music: music.clone(),
        probe,
        items: RefCell::default(),
        apps: RefCell::new(initial_apps),
        app_index: RefCell::new(initial_index),
        apps_dirty: Cell::new(false),
        frecency: RefCell::new(load_frecency()),
        emojis: OnceCell::new(),
        clips: RefCell::default(),
        clips_loaded: Cell::new(false),
        clip_generation: Cell::new(0),
        clip_jobs,
        clipboard: RefCell::default(),
        images: RefCell::default(),
        icons: RefCell::default(),
        math: RefCell::default(),
        rates: RefCell::default(),
        rates_loading: Cell::new(false),
        rates_failed: Cell::new(false),
        math_timer: RefCell::default(),
        math_proc: RefCell::default(),
        math_gen: Cell::new(0),
        append_timer: RefCell::default(),
        render_gen: Cell::new(0),
        built_rows: Cell::new(0),
        render_highlight: RefCell::default(),
        render_color: RefCell::default(),
        scripts: RefCell::new(user_scripts()),
        songrec: RefCell::default(),
        keep_query: Cell::new(false),
        keep_prefix: RefCell::default(),
    });
    state.launcher.wire(&state);
    // Bound both the number of cliphist processes and full-size image buffers.
    // Jobs for list rows removed by typing or closing are skipped before spawn.
    for _ in 0..2 {
        let (queue, weak) = (jobs.clone(), Rc::downgrade(&state));
        glib::spawn_future_local(async move {
            while let Ok((line, picture)) = queue.recv().await {
                if picture.upgrade().is_none() { continue; }
                let Some(s) = weak.upgrade() else { break };
                if !s.panel.is_open() { continue; }
                s.decode_image(line, picture).await;
            }
        });
    }
    // Re-index desktop entries only when installed apps actually change.
    let weak = Rc::downgrade(&state);
    let app_mon = gio::AppInfoMonitor::get();
    app_mon.connect_changed(move |_| {
        if let Some(state) = weak.upgrade() {
            state.apps_dirty.set(true);
        }
    });
    std::mem::forget(app_mon);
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
            let next = v.round() as i32;
            if e.width_request() != next {
                e.set_width_request(next);
            }
        }
    });

    let s = state.clone();
    panel.connect_opened(move || s.opened());
    let s = state.clone();
    panel.connect_closed(move || {
        s.shell.mark_anchor("overview", false);
        s.shell.mark_anchor("desktops", false);
        s.keep_query.set(false);
        s.keep_prefix.borrow_mut().clear();
        s.render_gen.set(s.render_gen.get().wrapping_add(1));
        if let Some(id) = s.append_timer.take() {
            id.remove();
        }
        s.math_gen.set(s.math_gen.get().wrapping_add(1));
        if let Some(id) = s.math_timer.take() {
            id.remove();
        }
        if let Some(proc) = s.math_proc.take() {
            proc.force_exit();
        }
        s.math.borrow_mut().clear();
        s.clip_generation.set(s.clip_generation.get().wrapping_add(1));
        s.clips.take();
        s.clipboard.take();
    });
    let s = state.clone();
    panel.connect_hidden(move || {
        s.grid.set_open(false);
        s.launcher.clear();
        while let Some(child) = s.list.first_child() {
            s.list.remove(&child);
        }
        s.built_rows.set(0);
        s.items.borrow_mut().clear();
        s.images.borrow_mut().clear();
        util::trim_heap();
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
    let s = Rc::downgrade(&state);
    keys.connect_key_released(move |_, key, _, _| {
        if matches!(key, gdk::Key::Control_L | gdk::Key::Control_R) && let Some(s) = s.upgrade() {
            s.launcher.root.remove_css_class("show-shortcuts");
        }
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
        self.results.reset();
        let launcher = launcher::enabled(&self.shell);
        crate::features::power::set_class(self.panel.window(), "with-launcher", launcher);
        self.desktops.set(WORKSPACES.with(Cell::take));
        self.show_songrec(None);
        let height = self.shell.focused_monitor().map_or(1080, |m| m.geometry().height());
        self.scroller.set_max_content_height((height - 190).clamp(140, 600));
        if self.apps_dirty.replace(false) {
            let apps = search::apps();
            self.app_index.replace(build_app_index(&apps));
            self.apps.replace(apps);
            self.scripts.replace(user_scripts());
        }
        self.clips_loaded.set(false);
        if launcher && !self.desktops.get() { self.launcher.populate(self); }
        let prev = self.text();
        match PENDING.with(|p| p.take()) {
            Some(text) => {
                self.preset(&text, true);
                if prev == text {
                    self.changed();
                }
            }
            None => {
                self.keep_query.set(false);
                self.keep_prefix.borrow_mut().clear();
                self.entry.set_text("");
                if prev.is_empty() {
                    self.changed();
                }
            }
        }
        self.entry.grab_focus();
        self.entry.set_position(-1);
    }

    /// Opens into `text` (a prefix), as ii's toggleClipboard / toggleEmojis do.
    fn preset(self: &Rc<Self>, text: &str, jump: bool) {
        self.keep_query.set(true);
        self.keep_prefix.replace(text.to_owned());
        self.entry.set_text(text);
        self.entry.set_position(-1);
        if jump && !launcher::enabled(&self.shell) {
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
        let launcher = launcher::enabled(&self.shell);
        if launcher {
            // A fixed-width launcher never reallocates the list while typing.
            self.width.jump(435.0);
        } else {
            self.width.animate_to(if text.is_empty() { WIDTH_COLLAPSED } else { WIDTH_TYPING });
        }
        self.icon.set_label(prefix_icon(&text));
        self.icon.remove_css_class("working");
        let spaces = text.is_empty() && (!launcher || self.desktops.get());
        let home = text.is_empty() && !spaces;
        self.launcher.root.set_visible(home);
        // Keep the action buttons under the pointer while results replace the grid.
        let in_menu = launcher && !self.desktops.get();
        self.search_box.set_width_request(if in_menu { self.launcher.root.width_request() } else { -1 });
        self.search_box.set_halign(if in_menu { gtk::Align::Fill } else { gtk::Align::Center });
        if spaces { self.panel.center_top(); }
        self.shell.mark_anchor("overview", !self.desktops.get());
        self.shell.mark_anchor("desktops", self.desktops.get());
        self.grid_slot.set_visible(spaces);
        self.grid.set_open(spaces);
        if text.starts_with(search::CLIPBOARD) && !self.clips_loaded.replace(true) {
            self.read_clipboard();
            self.load_clips();
        }
        if rates::amount(&text).is_some() {
            self.load_rates();
            crate::features::power::set_class(&self.icon, "working", self.rates_loading.get());
        }
        if search::wants_math(&text) {
            self.schedule_math(&text);
        } else {
            self.math_gen.set(self.math_gen.get().wrapping_add(1));
            if let Some(id) = self.math_timer.take() {
                id.remove();
            }
            if let Some(proc) = self.math_proc.take() {
                proc.force_exit();
            }
            self.math.borrow_mut().clear();
        }
        self.render(0);
    }

    fn open_windows(&self) -> Vec<search::WinEntry> {
        let state = self.shell.niri().state();
        let index = self.app_index.borrow();
        let mut wins: Vec<search::WinEntry> = state
            .windows
            .windows
            .values()
            .map(|w| {
                let app_id = w.app_id.clone().unwrap_or_default();
                let title = w.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| app_id.clone());
                let workspace = w
                    .workspace_id
                    .and_then(|id| state.workspaces.workspaces.get(&id))
                    .map(|ws| ws.name.clone().unwrap_or_else(|| ws.idx.to_string()))
                    .unwrap_or_default();
                let lower = app_id.to_lowercase();
                let icon = index.get(&lower).cloned();
                search::WinEntry { id: w.id, title, app_id, workspace, icon }
            })
            .collect();
        wins.sort_by(|a, b| a.workspace.cmp(&b.workspace).then_with(|| a.title.cmp(&b.title)));
        wins
    }

    fn query(&self, text: &str) -> Vec<Item> {
        let apps = self.apps.borrow();
        let windows = if text.starts_with(search::WINDOW)
            || (search::active_prefix(text).is_none() && text.trim().chars().nth(1).is_some())
        { self.open_windows() } else { Vec::new() };
        let frecency = self.frecency.borrow();
        let clips = self.clips.borrow();
        let emojis: &[&'static str] = if text.starts_with(search::EMOJIS) {
            self.emojis.get_or_init(search::emojis).as_slice()
        } else {
            &[]
        };
        let math = self.math.borrow();
        let scripts = self.scripts.borrow();
        let rates = self.rates.borrow();
        let (home, currencies) = rates::currencies();
        let rates_note = if self.rates_failed.get() { t!("The National Bank of Kazakhstan did not respond") } else { t!("Loading today's rates…") };
        let src = search::Sources {
            apps: &apps,
            windows: &windows,
            frecency: &frecency,
            clips: &clips,
            emojis,
            math: &math,
            rates: rates.as_ref(),
            rates_note,
            home: &home,
            currencies: &currencies,
            scripts: &scripts,
        };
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
        if !self.panel.is_open() { return; }
        self.results.transition();
        let text = self.text();
        let mut items = self.query(&text);
        if !text.starts_with(search::APP) { items.truncate(MAX_ROWS); }
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let shown = !text.is_empty();
        self.sep.set_visible(shown);
        self.scroller.set_visible(shown);
        let highlight = search::clean_any_prefix(&text).to_owned();
        let color = hex(&self.probe.color());
        self.render_highlight.replace(highlight.clone());
        self.render_color.replace(color.clone());
        let total = items.len();
        let initial = FIRST_ROWS.min(total);
        for item in items.iter().take(initial) {
            let row = self.row(item, &highlight, &color);
            self.list.append(&row);
        }
        if shown && total == 0 {
            let empty = gtk::Label::builder()
                .label(t!("Nothing found"))
                .css_classes(["dim", "ov-empty"])
                .margin_top(14)
                .margin_bottom(14)
                .build();
            let row = gtk::ListBoxRow::builder()
                .activatable(false)
                .selectable(false)
                .focusable(false)
                .child(&empty)
                .build();
            self.list.append(&row);
        }
        self.built_rows.set(initial);
        let generation = self.render_gen.get().wrapping_add(1);
        self.render_gen.set(generation);
        if let Some(id) = self.append_timer.take() {
            id.remove();
        }
        if total > initial {
            self.append_later(generation, highlight, color);
        }
        self.items.replace(items);
        if total > 0 {
            self.select(select.min(total - 1));
        }
    }

    /// Materializes rows up to `target` immediately so Down/Page_Down never stall
    /// waiting for the 350ms background append delay.
    fn ensure_rows(self: &Rc<Self>, target: usize) {
        let items = self.items.borrow();
        let total = items.len();
        let need = target.min(total);
        let have = self.built_rows.get();
        if have >= need {
            return;
        }
        let highlight = self.render_highlight.borrow().clone();
        let color = self.render_color.borrow().clone();
        for item in &items[have..need] {
            let row = self.row(item, &highlight, &color);
            self.list.append(&row);
        }
        self.built_rows.set(need);
    }

    /// Appends the rows past `built_rows`, a batch per frame, once typing has paused.
    fn append_later(self: &Rc<Self>, generation: u64, highlight: String, color: String) {
        if let Some(id) = self.append_timer.take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(APPEND_DELAY, move || {
            let Some(s) = weak.upgrade() else { return };
            s.append_timer.take();
            if s.render_gen.get() == generation {
                s.append_rows(generation, highlight, color);
            }
        });
        self.append_timer.replace(Some(id));
    }

    fn append_rows(self: &Rc<Self>, generation: u64, highlight: String, color: String) {
        let weak = Rc::downgrade(self);
        self.list.add_tick_callback(move |_, _| {
            let Some(s) = weak.upgrade() else { return glib::ControlFlow::Break };
            if s.render_gen.get() != generation {
                return glib::ControlFlow::Break;
            }
            let items = s.items.borrow();
            let total = items.len();
            let from = s.built_rows.get().min(total);
            let end = (from + ROWS_PER_FRAME).min(total);
            for item in &items[from..end] {
                let row = s.row(item, &highlight, &color);
                s.list.append(&row);
            }
            s.built_rows.set(end);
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
            let kind = match item.kind.as_str() {
                "Action" => t!("Action"), "Command" => t!("Command"), "Math result" => t!("Math result"),
                "Emoji" => t!("Emoji"), "Web search" => t!("Web search"), "Currency" => t!("Currency"),
                other => other,
            };
            text.append(&label(kind, &["ov-item-type"]));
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
            let action = match item.verb.as_str() {
                "Run" => t!("Run"), "Open" => t!("Open"), "Copy" => t!("Copy"),
                "Focus" => tc!("verb", "Focus"), "Search" => tc!("verb", "Search"), other => other,
            };
            let verb = label(action, &["ov-verb"]);
            verb.set_valign(gtk::Align::Center);
            body.append(&verb);
        }
        if !item.actions.is_empty() && matches!(&item.run, Run::App(..)) {
            let button = icon_button("more_horiz", t!("Application actions"));
            let (actions, weak) = (item.actions.clone(), Rc::downgrade(self));
            button.connect_clicked(move |b| {
                if let Some(state) = weak.upgrade() { state.application_menu(b, &actions); }
            });
            body.append(&button);
        } else if !item.actions.is_empty() {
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

    fn application_menu(self: &Rc<Self>, anchor: &gtk::Button, actions: &[search::Sub]) {
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        let popup = gtk::Popover::builder().has_arrow(false).child(&list).css_classes(["tray-menu"]).build();
        popup.set_parent(anchor);
        for action in actions {
            let label = gtk::Label::builder().label(&action.name).xalign(0.).max_width_chars(36)
                .ellipsize(pango::EllipsizeMode::End).build();
            let b = gtk::Button::builder().child(&label).css_classes(["app-menu-entry"]).build();
            util::set_pointer(&b);
            let (weak, menu, run) = (Rc::downgrade(self), popup.downgrade(), action.run.clone());
            b.connect_clicked(move |_| {
                if let Some(popup) = menu.upgrade() { popup.popdown(); }
                if let Some(state) = weak.upgrade() { state.execute(&run); }
            });
            list.append(&b);
        }
        self.panel.hold(true);
        let panel = self.panel.clone();
        popup.connect_unmap(move |p| {
            panel.hold(false);
            let p = p.clone();
            glib::idle_add_local_once(move || {
                if p.parent().is_some() { p.unparent(); }
            });
        });
        popup.popup();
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
        if icons.len() >= MAX_CACHED_ICONS {
            icons.clear();
        }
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
        } else {
            let queued = Cell::new(false);
            let line = line.to_owned();
            let jobs = self.clip_jobs.clone();
            picture.connect_map(move |p| {
                if !queued.replace(true) {
                    let _ = jobs.try_send((line.clone(), p.downgrade()));
                }
            });
        }
        picture
    }

    async fn decode_image(&self, line: String, picture: glib::WeakRef<gtk::Picture>) {
        if let Some(texture) = self.images.borrow().get(&line) {
            if let Some(p) = picture.upgrade() { size_image(&p, texture); }
            return;
        }
        let generation = self.clip_generation.get();
        let Ok(proc) = gio::Subprocess::newv(
            &["cliphist".as_ref(), "decode".as_ref()],
            gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        ) else {
            return;
        };
        let input = glib::Bytes::from(line.as_bytes());
        let Ok((Some(bytes), _)) = proc.communicate_future(Some(&input)).await else { return };
        if generation != self.clip_generation.get() || picture.upgrade().is_none() { return; }
        let decoded = gio::spawn_blocking(move || decode_scaled_clip(&bytes)).await.ok().flatten();
        let Some((pixels, w, h, stride, alpha)) = decoded else { return };
        if generation != self.clip_generation.get() { return; }
        let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
        let texture: gdk::Texture = gdk::MemoryTexture::new(w, h, format, &pixels, stride).into();
        if let Some(p) = picture.upgrade() {
            size_image(&p, &texture);
        }
        let mut images = self.images.borrow_mut();
        if images.len() >= MAX_CACHED_IMAGES {
            images.clear();
        }
        images.insert(line, texture);
    }

    fn select(self: &Rc<Self>, index: usize) {
        self.ensure_rows(index + 1);
        let Some(row) = self.list.row_at_index(index as i32) else { return };
        self.list.select_row(Some(&row));
        if row.width() == 0 || row.height() == 0 {
            // A new row still has only its CSS padding before the first layout.
            let weak = Rc::downgrade(self);
            row.add_tick_callback(move |row, _| {
                if !row.is_selected() || !row.is_mapped() { return glib::ControlFlow::Break; }
                if row.width() == 0 || row.height() == 0 { return glib::ControlFlow::Continue; }
                if let Some(s) = weak.upgrade() { s.reveal_row(row); }
                glib::ControlFlow::Break
            });
        } else { self.reveal_row(&row); }
    }

    fn reveal_row(&self, row: &gtk::ListBoxRow) {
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
        if empty && self.launcher.root.is_visible() && self.launcher.key(self, key, mods) {
            return glib::Propagation::Stop;
        }
        let rows = self.items.borrow().len();
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        if ctrl && rows > 0 {
            // Ctrl+J/N and Ctrl+K/P navigate without leaving home row; Ctrl+1..9 launch directly.
            match key {
                gdk::Key::j | gdk::Key::J | gdk::Key::n | gdk::Key::N => {
                    self.select((self.selected() + 1).min(rows - 1));
                    return glib::Propagation::Stop;
                }
                gdk::Key::k | gdk::Key::K | gdk::Key::p | gdk::Key::P => {
                    self.select(self.selected().saturating_sub(1));
                    return glib::Propagation::Stop;
                }
                _ => {
                    if let Some(digit) = key.to_unicode().and_then(|c| c.to_digit(10))
                        && (1..=9).contains(&digit)
                        && ((digit - 1) as usize) < rows
                    {
                        self.activate((digit - 1) as i32);
                        return glib::Propagation::Stop;
                    }
                }
            }
        }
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
                    let current = self.text();
                    let completed = match search::active_prefix(&current) {
                        Some(p) if !name.starts_with(p) => format!("{p}{name}"),
                        _ => name,
                    };
                    self.entry.set_text(&completed);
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
        match run {
            Run::App(info, id, terminal) => {
                if !id.is_empty() && !util::is_test() {
                    let mut frec = self.frecency.borrow_mut();
                    *frec.entry(id.clone()).or_insert(0) += 1;
                    save_frecency(&frec);
                }
                if *terminal {
                    let cmd = info.commandline().map(|c| search::strip_field_codes(&c.to_string_lossy())).unwrap_or_default();
                    util::spawn(&format!("{} -e '{}'", search::TERMINAL, cmd.replace('\'', r"'\''")));
                } else {
                    util::launch_app_info(info);
                }
            }
            Run::FocusWindow(id) => self.shell.niri().action(niri_ipc::Action::FocusWindow { id: *id }),
            // A calculation or rate lookup may still be in progress.
            Run::Copy(text) if text.is_empty() => return,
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
                    if proc.communicate_future(Some(&input)).await.is_err() || !proc.is_successful() {
                        log::warn!("overview: cliphist could not remove the entry");
                        return;
                    }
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
                util::open_uri(&uri);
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
        let switchwall = ii.join("switchwall.sh");
        match action {
            "accentcolor" if switchwall.is_file() => {
                let sw = switchwall.to_string_lossy();
                let mut argv = vec![sw.as_ref(), "--noswitch", "--color"];
                if !args.is_empty() {
                    argv.push(args);
                }
                util::spawn_argv(&argv);
            }
            "dark" | "light" => {
                // If the active style has a day/night twin (kami <-> yoru), switch it natively.
                let cur = self.shell.style().current();
                if action == "dark" && cur == "kami" {
                    let _ = self.shell.style().apply("yoru");
                } else if action == "light" && cur == "yoru" {
                    let _ = self.shell.style().apply("kami");
                } else if switchwall.is_file() {
                    util::spawn_argv(&[&switchwall.to_string_lossy(), "--mode", action, "--noswitch"]);
                }
            }
            "konachanwallpaper" => {
                let script = ii.join("random/random_konachan_wall.sh");
                if script.is_file() {
                    util::spawn_argv(&[&script.to_string_lossy()]);
                } else {
                    util::spawn_argv(&["yamato-wallpaper"]);
                }
            }
            "todo" => {
                let argv = ["todo".to_owned(), "add".to_owned(), args.to_owned()];
                match self.shell.run_command(&argv) {
                    Ok(msg) => self.shell.osd().show("完", &msg, None),
                    Err(e) => self.shell.notify("Todo", &e),
                }
            }
            "wallpaper" | "settings" | "system" | "bluetooth" | "vpn" => {
                if let Err(e) = self.shell.open_panel(action) {
                    log::warn!("overview: {e}");
                }
            }
            "wifi" => {
                if let Err(e) = self.shell.open_panel("network") {
                    log::warn!("overview: {e}");
                }
            }
            "style" => {
                let arg = if args.is_empty() { "next" } else { args.trim() };
                if let Err(e) = self.shell.run_command(&["style".into(), arg.into()]) {
                    self.shell.notify("Style", &e);
                }
            }
            "dnd" => {
                let arg = if args.is_empty() { "toggle" } else { args.trim() };
                if let Ok(state) = self.shell.run_command(&["dnd".into(), arg.into()]) {
                    self.shell.osd().show("静", &format!("DND {state}"), None);
                }
            }
            "dt" => {
                let mut argv = vec!["dt".to_owned()];
                if args.trim().is_empty() {
                    argv.push("toggle".into());
                } else {
                    argv.extend(args.split_whitespace().map(str::to_owned));
                }
                if let Err(e) = self.shell.run_command(&argv) {
                    self.shell.notify("Devil Trigger", &e);
                }
            }
            "game" => {
                let arg = if args.is_empty() { "toggle" } else { args.trim() };
                let _ = self.shell.run_command(&["game".into(), arg.into()]);
            }
            "night" => {
                let _ = self.shell.open_panel("quick");
            }
            "reload" => {
                let _ = self.shell.run_command(&["reload".into()]);
                self.shell.osd().show("更", "Style reloaded", None);
            }
            "lock" => util::spawn_argv(&["sh", "-c", "loginctl lock-session; sleep 1; pidof -q hyprlock || exec yamato-lock"]),
            "suspend" => util::spawn_argv(&["yamato-suspend"]),
            "wipeclipboard" => util::spawn_argv(&["cliphist", "wipe"]),
            _ => {}
        }
    }

    fn load_clips(self: &Rc<Self>) {
        let generation = self.clip_generation.get();
        let Ok(proc) = gio::Subprocess::newv(
            &["cliphist".as_ref(), "list".as_ref()],
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        ) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok((Some(out), _)) = proc.communicate_future(None).await else { return };
            let Some(s) = weak.upgrade().filter(|s| s.clip_generation.get() == generation) else { return };
            let text = String::from_utf8_lossy(&out);
            s.clips.replace(text.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect());
            if s.text().starts_with(search::CLIPBOARD) {
                s.render(s.selected());
            }
        });
    }

    fn read_clipboard(self: &Rc<Self>) {
        let generation = self.clip_generation.get();
        let Some(display) = gdk::Display::default() else { return };
        let clipboard = display.clipboard();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let text = clipboard.read_text_future().await.ok().flatten().map(|t| t.to_string()).unwrap_or_default();
            let Some(s) = weak.upgrade().filter(|s| s.clip_generation.get() == generation) else { return };
            let changed = *s.clipboard.borrow() != text;
            s.clipboard.replace(text);
            if changed && s.text().starts_with(search::CLIPBOARD) {
                s.render(s.selected());
            }
        });
    }

    /// Today's rates from the cache, else fetched once on a worker; the list is
    /// shown again when they arrive.
    fn load_rates(self: &Rc<Self>) {
        let today = chrono::Local::now().format("%d.%m.%Y").to_string();
        let fresh = self.rates.borrow().as_ref().is_some_and(|r| r.date == today);
        if fresh || self.rates_loading.get() {
            return;
        }
        if let Some(cached) = rates::cached() {
            self.rates.replace(Some(cached));
            return;
        }
        self.rates_loading.set(true);
        self.icon.add_css_class("working");
        self.rates_failed.set(false);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(rates::fetch).await.unwrap_or_else(|_| Err("worker panicked".into()));
            let Some(s) = weak.upgrade() else { return };
            s.rates_loading.set(false);
            s.icon.remove_css_class("working");
            match result {
                Ok(r) => {
                    s.rates.replace(Some(r));
                }
                Err(e) => {
                    log::warn!("currency rates: {e}");
                    s.rates_failed.set(true);
                }
            }
            if rates::amount(&s.text()).is_some() {
                s.render(s.selected());
            }
        });
    }

    fn schedule_math(self: &Rc<Self>, text: &str) {
        // Enter during the debounce must never copy the previous answer.
        self.math.borrow_mut().clear();
        if let Some(id) = self.math_timer.take() {
            id.remove();
        }
        if let Some(proc) = self.math_proc.take() {
            proc.force_exit();
        }
        let generation = self.math_gen.get().wrapping_add(1);
        self.math_gen.set(generation);
        let expr = search::math_expression(text).trim().to_owned();
        if expr.is_empty() {
            self.math.borrow_mut().clear();
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(MATH_DELAY, move || {
            let Some(s) = weak.upgrade() else { return };
            s.math_timer.take();
            let Ok(proc) = gio::Subprocess::newv(
                &["qalc".as_ref(), "-t".as_ref(), "--".as_ref(), expr.as_ref()],
                gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
            ) else {
                return;
            };
            s.math_proc.replace(Some(proc.clone()));
            let weak = Rc::downgrade(&s);
            glib::spawn_future_local(async move {
                let Ok((Some(out), _)) = proc.communicate_future(None).await else { return };
                let Some(s) = weak.upgrade().filter(|s| s.math_gen.get() == generation) else { return };
                s.math_proc.take();
                let result = if proc.is_successful() {
                    let out = String::from_utf8_lossy(&out);
                    out.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned()
                } else {
                    String::new()
                };
                if *s.math.borrow() != result {
                    s.math.replace(result);
                    s.render_math();
                }
            });
        });
        self.math_timer.replace(Some(id));
    }

    fn show_songrec(&self, result: Option<&str>) {
        let busy = self.songrec.borrow().is_some();
        let hint = if busy {
            t!("Stop recognition")
        } else {
            t!("Recognize music")
        };
        if busy {
            let bars = gtk::Box::builder().spacing(2).halign(gtk::Align::Center)
                .valign(gtk::Align::Center).can_target(false).css_classes(["ov-wave"]).build();
            for _ in 0..5 {
                bars.append(&gtk::Box::builder().css_classes(["ov-band"]).build());
            }
            self.music.set_child(Some(&bars));
        } else {
            self.music.set_child(Some(&util::icon("music_cast")));
        }
        crate::features::power::set_class(&self.music, "toggled", busy);
        self.music.set_tooltip_text(Some(hint));
        self.music.update_property(&[gtk::accessible::Property::Label(hint)]);
        self.entry.set_placeholder_text(Some(if busy {
            t!("Listening… Click the wave to cancel")
        } else if let Some(result) = result {
            result
        } else if launcher::enabled(&self.shell) {
            t!("Find an application or a window")
        } else {
            t!("Search and commands")
        }));
    }

    fn toggle_songrec(self: &Rc<Self>) {
        if let Some(proc) = self.songrec.take() {
            proc.send_signal(15);
            self.show_songrec(None);
            return;
        }
        let proc = match gio::Subprocess::newv(&["yamato-songrec".as_ref()], gio::SubprocessFlags::STDOUT_PIPE) {
            Ok(p) => p,
            Err(e) => {
                self.shell.notify(t!("Could not recognize the track"), &format!("yamato-songrec: {e}"));
                return;
            }
        };
        self.songrec.replace(Some(proc.clone()));
        self.show_songrec(None);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let output = proc.communicate_utf8_future(None).await;
            let Some(s) = weak.upgrade() else { return };
            // A cancelled request may finish after another recording started.
            if s.songrec.borrow().as_ref() != Some(&proc) { return; }
            s.songrec.take();
            let title = output.ok().and_then(|(out, _)| out);
            let text = title.as_deref().map(str::trim).filter(|v| !v.is_empty());
            s.show_songrec(text.or(Some(t!("Could not recognize the track"))));
        });
    }
}

/// ii's search icon for the prefix the query starts with.
fn prefix_icon(text: &str) -> &'static str {
    if rates::amount(text).is_some() {
        return "currency_exchange";
    }
    match text.chars().next().map(String::from).as_deref() {
        Some(search::ACTION) => "settings_suggest",
        Some(search::APP) => "apps",
        Some(search::CLIPBOARD) => "content_paste_search",
        Some(search::EMOJIS) => "add_reaction",
        Some(search::MATH) => "calculate",
        Some(search::SHELL) => "terminal",
        Some(search::WEB) => "travel_explore",
        Some(search::WINDOW) => "web_asset",
        _ => "search",
    }
}

fn decode_scaled_clip(bytes: &glib::Bytes) -> Option<(glib::Bytes, i32, i32, usize, bool)> {
    let stream = gio::MemoryInputStream::from_bytes(bytes);
    let pixbuf = gdk_pixbuf::Pixbuf::from_stream_at_scale(
        &stream,
        IMAGE_MAX_WIDTH as i32,
        IMAGE_MAX_HEIGHT as i32,
        true,
        gio::Cancellable::NONE,
    )
    .ok()?;
    let (w, h, stride, alpha) = (
        pixbuf.width(),
        pixbuf.height(),
        pixbuf.rowstride() as usize,
        pixbuf.has_alpha(),
    );
    let pixels = pixbuf.read_pixel_bytes();
    Some((pixels, w, h, stride, alpha))
}

fn build_app_index(apps: &[search::App]) -> HashMap<String, gio::Icon> {
    let mut index = HashMap::with_capacity(apps.len() * 2);
    for a in apps {
        let Some(icon) = a.info.icon() else { continue };
        let stem = a.id.trim_end_matches(".desktop").to_lowercase();
        if let Some(tail) = stem.rsplit('.').next()
            && tail != stem
        {
            index.entry(tail.to_owned()).or_insert_with(|| icon.clone());
        }
        index.entry(stem).or_insert(icon);
    }
    index
}

fn frecency_path() -> std::path::PathBuf {
    util::state_dir().join("launch-history.json")
}

fn load_frecency() -> HashMap<String, u32> {
    std::fs::read_to_string(frecency_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_frecency(map: &HashMap<String, u32>) {
    if let Ok(json) = serde_json::to_vec(map) {
        let path = frecency_path();
        gio::spawn_blocking(move || {
            let _ = util::write_atomic(&path, &json);
        });
    }
}

fn icon_button(name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .css_classes(["ov-bar-button"])
        .child(&util::icon(name))
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .focusable(false)
        .build();
    util::set_pointer(&button);
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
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
        assert_eq!(prefix_icon("$12"), "currency_exchange");
        assert_eq!(prefix_icon("$ls"), "terminal");
    }

    #[test]
    fn field_codes_are_dropped() {
        assert_eq!(search::strip_field_codes("htop %F --tree"), "htop --tree");
    }
}
