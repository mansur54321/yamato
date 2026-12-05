//! The "wallpaper" panel (Ctrl+Super+T), quickshell ii's wallpaper selector
//! (WallpaperSelectorContent.qml): quick folders on the left, an address bar, a
//! four-column grid of previews and a floating toolbar with search. A picked
//! image goes through `yamato-wallpaper set`, i.e. ii's switchwall.sh, which also
//! regenerates the Material colours.
//!
//! Previews are the freedesktop "large" thumbnails ii uses; missing ones are made
//! on two worker threads, only for cells on screen, and written back to the cache.
//! Textures live while the panel is open.

mod thumbs;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gtk::{gdk, gio, glib, prelude::*};

use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

/// Appearance.qml: wallpaperSelectorWidth/Height minus the elevation margins and
/// the card's 1 px border.
const WIDTH: i32 = 1178;
const HEIGHT: i32 = 668;
const COLUMNS: u32 = 4;
/// Grid width / 4 / (4 / 3), ii's cellHeight.
const CELL_HEIGHT: i32 = 193;
/// The thumbnail area of a cell, for cropping previews to it.
const THUMB: (i32, i32) = (229, 145);
const EXTENSIONS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "avif", "bmp", "svg"];

pub fn init(shell: &Shell) {
    shell.register_panel("wallpaper", build);
}

#[derive(Clone)]
struct Entry {
    path: String,
    name: String,
    is_dir: bool,
}

/// One recycled grid cell.
struct Item {
    root: gtk::Box,
    picture: gtk::Picture,
    folder: gtk::Image,
    name: gtk::Label,
    pos: Cell<u32>,
    path: RefCell<String>,
}

struct State {
    me: RefCell<std::rc::Weak<State>>,
    panel: RefCell<Option<Panel>>,
    dir: RefCell<PathBuf>,
    history: RefCell<Vec<PathBuf>>,
    history_at: Cell<usize>,
    /// ii's breadcrumb keeps the deeper path while going up it.
    crumb: RefCell<PathBuf>,
    listing: RefCell<Vec<Entry>>,
    shown: RefCell<Vec<Entry>>,
    model: gtk::StringList,
    current: Cell<u32>,
    items: RefCell<Vec<Rc<Item>>>,
    textures: RefCell<HashMap<String, gdk::Texture>>,
    failed: RefCell<HashSet<String>>,
    thumbs: thumbs::Loader,
    /// (done, queued) for the progress bar.
    progress_count: Cell<(u32, u32)>,
    /// Bumped on every folder load so stale async listings are ignored.
    load_gen: Cell<u64>,
    dark: Cell<bool>,
    wallpaper: RefCell<String>,
    places: RefCell<Vec<(Option<PathBuf>, gtk::Button, gtk::Label)>>,
    crumbs: gtk::Box,
    address_stack: gtk::Stack,
    address: gtk::Entry,
    edit: gtk::Button,
    grid: gtk::GridView,
    search: gtk::Entry,
    mode: gtk::Label,
    progress: gtk::ProgressBar,
}

fn build(shell: &Shell) -> Panel {
    let root = gtk::Box::builder().css_classes(["wps"]).build();
    root.set_size_request(WIDTH, HEIGHT);

    // Left: "Pick a wallpaper" and the quick folders.
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(false).css_classes(["wps-side"]).build();
    side.append(&gtk::Label::builder().label("Pick a wallpaper").xalign(0.0).css_classes(["wps-title"]).build());
    let places_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["wps-places"]).build();
    side.append(&places_box);
    root.append(&side);

    // Right: the address bar over the grid.
    let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    let address_bar = gtk::Box::builder().css_classes(["wps-address"]).build();
    let up = icon_button("drive_folder_upload", "wps-address-button");
    address_bar.append(&up);
    let crumbs = gtk::Box::builder().css_classes(["wps-crumbs"]).build();
    let crumbs_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .child(&crumbs)
        .build();
    let address = gtk::Entry::builder().css_classes(["wps-address-entry"]).hexpand(true).build();
    let address_stack = gtk::Stack::builder()
        .hexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .build();
    address_stack.add_named(&crumbs_scroll, Some("crumbs"));
    address_stack.add_named(&address, Some("entry"));
    address_bar.append(&address_stack);
    let edit = icon_button("edit", "wps-address-button");
    edit.set_tooltip_text(Some("Edit directory"));
    address_bar.append(&edit);
    main.append(&address_bar);

    let model = gtk::StringList::new(&[]);
    let factory = gtk::SignalListItemFactory::new();
    let grid = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(model.clone())))
        .factory(&factory)
        .min_columns(COLUMNS)
        .max_columns(COLUMNS)
        .can_focus(false)
        .css_classes(["wps-grid"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&grid)
        .css_classes(["wps-scroll"])
        .build();
    scroller.set_overflow(gtk::Overflow::Hidden);
    let region = gtk::Overlay::builder().child(&scroller).vexpand(true).build();
    let progress = gtk::ProgressBar::builder().valign(gtk::Align::Start).visible(false).css_classes(["wps-progress"]).build();
    region.add_overlay(&progress);

    let toolbar = gtk::Box::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .css_classes(["wps-toolbar"])
        .build();
    let picker = icon_button("open_in_new", "wps-tool");
    picker.set_tooltip_text(Some("Use the system file picker instead"));
    let random = icon_button("ifl", "wps-tool");
    random.set_tooltip_text(Some("Pick random from this folder"));
    let konachan = icon_button("cloud_download", "wps-tool");
    konachan.set_tooltip_text(Some("Random wallpaper from Konachan"));
    let mode_button = icon_button("dark_mode", "wps-tool");
    mode_button.set_tooltip_text(Some("Click to toggle light/dark mode\n(applied when wallpaper is chosen)"));
    let mode = mode_button.child().and_downcast::<gtk::Label>().expect("icon label");
    let search = gtk::Entry::builder().placeholder_text("Search wallpapers").css_classes(["wps-search"]).build();
    let close = icon_button("close", "wps-tool");
    close.set_tooltip_text(Some("Cancel wallpaper selection"));
    for w in [picker.upcast_ref::<gtk::Widget>(), random.upcast_ref(), konachan.upcast_ref(), mode_button.upcast_ref(), search.upcast_ref(), close.upcast_ref()] {
        toolbar.append(w);
    }
    region.add_overlay(&toolbar);
    main.append(&region);
    root.append(&main);

    let panel = Panel::new(shell, "wallpaper", Placement::TopCenter, Reveal::Down, &root);

    let (thumbs, results) = thumbs::Loader::new(THUMB);
    let state = Rc::new(State {
        me: Default::default(),
        panel: RefCell::new(Some(panel.clone())),
        dir: RefCell::new(default_dir()),
        history: Default::default(),
        history_at: Cell::new(0),
        crumb: RefCell::new(default_dir()),
        listing: Default::default(),
        shown: Default::default(),
        model,
        current: Cell::new(0),
        items: Default::default(),
        textures: Default::default(),
        failed: Default::default(),
        thumbs,
        progress_count: Cell::new((0, 0)),
        load_gen: Cell::new(0),
        dark: Cell::new(true),
        wallpaper: Default::default(),
        places: Default::default(),
        crumbs,
        address_stack,
        address,
        edit: edit.clone(),
        grid: grid.clone(),
        search: search.clone(),
        mode,
        progress,
    });
    *state.me.borrow_mut() = Rc::downgrade(&state);
    state.history.borrow_mut().push(default_dir());

    for (icon, name, path) in places() {
        let button = gtk::Button::builder().focus_on_click(false).css_classes(["wps-place"]).build();
        let row = gtk::Box::builder().spacing(5).build();
        let glyph = util::icon(icon);
        glyph.set_visible(!icon.is_empty());
        row.append(&glyph);
        row.append(&gtk::Label::builder().label(name).xalign(0.0).hexpand(true).build());
        button.set_child(Some(&row));
        match &path {
            Some(p) => {
                let (w, p) = (Rc::downgrade(&state), p.clone());
                button.connect_clicked(move |_| {
                    if let Some(s) = w.upgrade() {
                        s.navigate(&p);
                    }
                });
            }
            None => button.set_sensitive(false),
        }
        places_box.append(&button);
        state.places.borrow_mut().push((path, button, glyph));
    }

    // Grid cells: hover makes a cell current, a click activates it.
    let w = Rc::downgrade(&state);
    factory.connect_setup(move |_, obj| {
        let Some(state) = w.upgrade() else { return };
        let list_item = obj.downcast_ref::<gtk::ListItem>().expect("list item");
        list_item.set_activatable(false);
        list_item.set_selectable(false);
        list_item.set_focusable(false);
        let item = state.new_item();
        list_item.set_child(Some(&item.root));
    });
    let w = Rc::downgrade(&state);
    factory.connect_bind(move |_, obj| {
        let Some(state) = w.upgrade() else { return };
        let list_item = obj.downcast_ref::<gtk::ListItem>().expect("list item");
        if let Some(item) = state.item_for(list_item) {
            state.bind(&item, list_item.position());
        }
    });
    let w = Rc::downgrade(&state);
    factory.connect_unbind(move |_, obj| {
        let Some(state) = w.upgrade() else { return };
        let list_item = obj.downcast_ref::<gtk::ListItem>().expect("list item");
        if let Some(item) = state.item_for(list_item) {
            state.thumbs.unwant(&item.path.borrow());
            item.picture.set_paintable(gdk::Paintable::NONE);
            item.path.borrow_mut().clear();
        }
    });
    let w = Rc::downgrade(&state);
    factory.connect_teardown(move |_, obj| {
        let Some(state) = w.upgrade() else { return };
        let list_item = obj.downcast_ref::<gtk::ListItem>().expect("list item");
        if let Some(child) = list_item.child() {
            state.items.borrow_mut().retain(|i| i.root.upcast_ref::<gtk::Widget>() != &child);
        }
    });

    let w = Rc::downgrade(&state);
    glib::spawn_future_local(async move {
        while let Ok((path, outcome)) = results.recv().await {
            let Some(state) = w.upgrade() else { break };
            state.thumbnail_done(path, outcome);
        }
    });

    let w = Rc::downgrade(&state);
    up.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            s.up();
        }
    });
    let w = Rc::downgrade(&state);
    edit.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            let editing = s.address_stack.visible_child_name().as_deref() == Some("entry");
            s.edit_address(!editing);
        }
    });
    let w = Rc::downgrade(&state);
    picker.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            util::spawn_argv(&[&script(), "set", "--mode", s.mode_name()]);
            s.close();
        }
    });
    let w = Rc::downgrade(&state);
    random.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            s.random();
        }
    });
    let w = Rc::downgrade(&state);
    konachan.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            util::spawn_argv(&[&script(), "konachan", "--mode", s.mode_name()]);
            s.close();
        }
    });
    let w = Rc::downgrade(&state);
    mode_button.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            s.dark.set(!s.dark.get());
            s.show_mode();
        }
    });
    let w = Rc::downgrade(&state);
    close.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            s.close();
        }
    });
    let w = Rc::downgrade(&state);
    search.connect_changed(move |_| {
        if let Some(s) = w.upgrade() {
            s.refilter();
        }
    });
    let focus = gtk::EventControllerFocus::new();
    let s = search.clone();
    focus.connect_enter(move |_| s.set_placeholder_text(Some("Search wallpapers")));
    let s = search.clone();
    focus.connect_leave(move |_| s.set_placeholder_text(Some("Hit \"/\" to search")));
    search.add_controller(focus);

    // ii's key map, ahead of the entries.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = Rc::downgrade(&state);
    keys.connect_key_pressed(move |_, key, _, mods| match w.upgrade() {
        Some(s) => s.key(key, mods),
        None => glib::Propagation::Proceed,
    });
    panel.window().add_controller(keys);

    // Mouse back/forward buttons walk the history.
    let buttons = gtk::GestureClick::builder().button(0).build();
    let w = Rc::downgrade(&state);
    buttons.connect_pressed(move |g, _, _, _| {
        let Some(s) = w.upgrade() else { return };
        match g.current_button() {
            8 => s.back(),
            9 => s.forward(),
            _ => {}
        }
    });
    root.add_controller(buttons);

    // The panel keeps the state alive; everything else holds weak refs.
    let s = state.clone();
    panel.connect_opened(move || {
        s.dark.set(super::sidebar_right::toggles::is_dark(&colors_path()));
        s.show_mode();
        *s.wallpaper.borrow_mut() = current_wallpaper().unwrap_or_default();
        s.edit_address(false);
        s.load();
        s.search.grab_focus();
    });
    let w = Rc::downgrade(&state);
    panel.connect_closed(move || {
        let Some(s) = w.upgrade() else { return };
        // Drop the cells' textures and the cache: nothing is kept while closed.
        s.load_gen.set(s.load_gen.get().wrapping_add(1));
        s.model.splice(0, s.model.n_items(), &[]);
        s.shown.borrow_mut().clear();
        s.textures.borrow_mut().clear();
        s.progress_count.set((0, 0));
        s.progress.set_visible(false);
    });
    panel
}

impl State {
    fn close(&self) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.close();
        }
    }

    fn mode_name(&self) -> &'static str {
        if self.dark.get() { "dark" } else { "light" }
    }

    fn show_mode(&self) {
        self.mode.set_label(if self.dark.get() { "dark_mode" } else { "light_mode" });
    }

    // ---- folders ------------------------------------------------------------------

    /// Goes to `path` (a file's folder for a file), as Wallpapers.setDirectory.
    fn navigate(&self, path: &Path) {
        let dir = if path.is_dir() {
            path.to_path_buf()
        } else if path.is_file() {
            match path.parent() {
                Some(p) => p.to_path_buf(),
                None => return,
            }
        } else {
            return;
        };
        let dir = normalize(&dir);
        if *self.dir.borrow() == dir {
            return;
        }
        let mut history = self.history.borrow_mut();
        history.truncate(self.history_at.get() + 1);
        history.push(dir.clone());
        self.history_at.set(history.len() - 1);
        drop(history);
        self.go(dir);
    }

    fn up(&self) {
        let parent = self.dir.borrow().parent().map(Path::to_path_buf);
        if let Some(parent) = parent {
            self.navigate(&parent);
        }
    }

    fn back(&self) {
        let at = self.history_at.get();
        if at > 0 {
            self.history_at.set(at - 1);
            let dir = self.history.borrow()[at - 1].clone();
            self.go(dir);
        }
    }

    fn forward(&self) {
        let at = self.history_at.get() + 1;
        let dir = self.history.borrow().get(at).cloned();
        if let Some(dir) = dir {
            self.history_at.set(at);
            self.go(dir);
        }
    }

    fn go(&self, dir: PathBuf) {
        if !self.crumb.borrow().starts_with(&dir) {
            *self.crumb.borrow_mut() = dir.clone();
        }
        *self.dir.borrow_mut() = dir;
        self.textures.borrow_mut().clear();
        self.failed.borrow_mut().clear();
        self.progress_count.set((0, 0));
        self.progress.set_visible(false);
        self.load();
    }

    /// Re-reads the folder off the main thread and redraws the address bar and quick folders.
    fn load(&self) {
        let dir = self.dir.borrow().clone();
        self.show_crumbs();
        for (path, button, glyph) in self.places.borrow().iter() {
            let on = path.as_deref() == Some(dir.as_path());
            set_class(button, "toggled", on);
            set_class(glyph, "fill", on);
        }
        let generation = self.load_gen.get().wrapping_add(1);
        self.load_gen.set(generation);
        let weak = self.me.borrow().clone();
        gtk::glib::spawn_future_local(async move {
            let entries = gtk::gio::spawn_blocking(move || list(&dir)).await.unwrap_or_default();
            let Some(s) = weak.upgrade().filter(|s| s.load_gen.get() == generation) else { return };
            *s.listing.borrow_mut() = entries;
            s.current.set(0);
            s.refilter();
            s.grid.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        });
    }

    fn refilter(&self) {
        let query = self.search.text().to_lowercase();
        let shown: Vec<Entry> = self.listing.borrow().iter().filter(|e| e.is_dir || matches(&query, &e.name)).cloned().collect();
        let paths: Vec<&str> = shown.iter().map(|e| e.path.as_str()).collect();
        *self.shown.borrow_mut() = shown.clone();
        self.model.splice(0, self.model.n_items(), &paths);
        let last = (shown.len() as u32).saturating_sub(1);
        if self.current.get() > last {
            self.current.set(last);
        }
        self.refresh_items();
    }

    fn show_crumbs(&self) {
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        let crumb = self.crumb.borrow().clone();
        let parts = crumb_parts(&crumb);
        let current = crumb_parts(&self.dir.borrow()).len() - 1;
        for (i, (label, target)) in parts.iter().enumerate() {
            let button = gtk::Button::builder().label(label.as_str()).focus_on_click(false).css_classes(["wps-crumb"]).build();
            set_class(&button, "toggled", i == current);
            set_class(&button, "leftmost", i == 0);
            set_class(&button, "rightmost", i == parts.len() - 1);
            let target = target.clone();
            let w = self.me.borrow().clone();
            button.connect_clicked(move |_| {
                if let Some(s) = w.upgrade() {
                    s.navigate(&target);
                }
            });
            self.crumbs.append(&button);
        }
    }

    fn edit_address(&self, on: bool) {
        if on {
            self.address.set_text(&self.dir.borrow().to_string_lossy());
            self.address_stack.set_visible_child_name("entry");
            self.address.grab_focus();
            self.address.set_position(-1);
        } else {
            self.address_stack.set_visible_child_name("crumbs");
            if self.address.has_focus() || self.address.focus_child().is_some() {
                self.search.grab_focus();
            }
        }
        set_class(&self.edit, "toggled", on);
        if let Some(icon) = self.edit.child() {
            set_class(&icon, "fill", on);
        }
    }

    // ---- grid ---------------------------------------------------------------------

    fn new_item(self: &Rc<Self>) -> Rc<Item> {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["wps-item"]).build();
        root.set_height_request(CELL_HEIGHT);
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .vexpand(true)
            .css_classes(["wps-thumb"])
            .build();
        picture.set_overflow(gtk::Overflow::Hidden);
        let folder = gtk::Image::builder().pixel_size(THUMB.1).vexpand(true).visible(false).build();
        let name = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .justify(gtk::Justification::Center)
            .css_classes(["wps-name"])
            .build();
        root.append(&picture);
        root.append(&folder);
        root.append(&name);
        let item = Rc::new(Item { root, picture, folder, name, pos: Cell::new(u32::MAX), path: Default::default() });

        let hover = gtk::EventControllerMotion::new();
        let (w, i) = (Rc::downgrade(self), Rc::downgrade(&item));
        hover.connect_enter(move |_, _, _| {
            if let (Some(s), Some(i)) = (w.upgrade(), i.upgrade()) {
                s.set_current(i.pos.get());
            }
        });
        item.root.add_controller(hover);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let (w, i) = (Rc::downgrade(self), Rc::downgrade(&item));
        click.connect_released(move |_, _, _, _| {
            if let (Some(s), Some(i)) = (w.upgrade(), i.upgrade()) {
                s.activate(i.pos.get());
            }
        });
        item.root.add_controller(click);
        self.items.borrow_mut().push(item.clone());
        item
    }

    fn item_for(&self, list_item: &gtk::ListItem) -> Option<Rc<Item>> {
        let child = list_item.child()?;
        self.items.borrow().iter().find(|i| i.root.upcast_ref::<gtk::Widget>() == &child).cloned()
    }

    fn bind(&self, item: &Item, pos: u32) {
        let Some(entry) = self.shown.borrow().get(pos as usize).cloned() else { return };
        item.pos.set(pos);
        *item.path.borrow_mut() = entry.path.clone();
        item.name.set_label(&entry.name);
        item.picture.set_visible(!entry.is_dir);
        item.folder.set_visible(entry.is_dir);
        if entry.is_dir {
            item.folder.set_icon_name(Some(&folder_icon(&entry)));
            item.picture.set_paintable(gdk::Paintable::NONE);
        } else if let Some(texture) = self.textures.borrow().get(&entry.path) {
            item.picture.set_paintable(Some(texture));
        } else {
            item.picture.set_paintable(gdk::Paintable::NONE);
            if !self.failed.borrow().contains(&entry.path) && self.thumbs.want(&entry.path) {
                let (done, queued) = self.progress_count.get();
                self.progress_count.set((done, queued + 1));
                self.show_progress();
            }
        }
        self.style_item(item);
    }

    fn thumbnail_done(&self, path: String, outcome: thumbs::Outcome) {
        self.thumbs.answered(&path);
        let (done, queued) = self.progress_count.get();
        self.progress_count.set((done + 1, queued));
        match outcome {
            thumbs::Outcome::Done(decoded) => {
                let texture = decoded.texture();
                for item in self.items.borrow().iter().filter(|i| *i.path.borrow() == path) {
                    item.picture.set_paintable(Some(&texture));
                }
                if self.shown.borrow().iter().any(|e| e.path == path) {
                    let mut cache = self.textures.borrow_mut();
                    // Keep the in-memory thumbnail cache bounded when browsing huge folders.
                    if cache.len() >= 96 {
                        let visible: HashSet<String> =
                            self.items.borrow().iter().map(|i| i.path.borrow().clone()).collect();
                        cache.retain(|k, _| visible.contains(k));
                    }
                    cache.insert(path, texture);
                }
            }
            thumbs::Outcome::Failed => {
                self.failed.borrow_mut().insert(path);
            }
            // Scrolled away before its turn; a cell showing it again asks again.
            thumbs::Outcome::Skipped => {
                if self.items.borrow().iter().any(|i| *i.path.borrow() == path) && self.thumbs.want(&path) {
                    let (done, queued) = self.progress_count.get();
                    self.progress_count.set((done, queued + 1));
                }
            }
        }
        self.show_progress();
    }

    fn show_progress(&self) {
        let (done, queued) = self.progress_count.get();
        if done >= queued {
            self.progress_count.set((0, 0));
            self.progress.set_visible(false);
            return;
        }
        self.progress.set_fraction(f64::from(done) / f64::from(queued));
        self.progress.set_visible(true);
    }

    fn style_item(&self, item: &Item) {
        let current = item.pos.get() == self.current.get();
        let active = !current && *item.path.borrow() == *self.wallpaper.borrow();
        set_class(&item.root, "current", current);
        set_class(&item.root, "active", active);
    }

    fn refresh_items(&self) {
        for item in self.items.borrow().iter() {
            self.style_item(item);
        }
    }

    fn set_current(&self, pos: u32) {
        if pos as usize >= self.shown.borrow().len() {
            return;
        }
        self.current.set(pos);
        self.refresh_items();
    }

    fn move_current(&self, delta: i64) {
        let len = self.shown.borrow().len() as i64;
        if len == 0 {
            return;
        }
        let pos = (i64::from(self.current.get()) + delta).clamp(0, len - 1) as u32;
        self.set_current(pos);
        self.grid.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
    }

    /// A folder opens; an image becomes the wallpaper and the panel closes.
    fn activate(&self, pos: u32) {
        let Some(entry) = self.shown.borrow().get(pos as usize).cloned() else { return };
        if entry.is_dir {
            self.navigate(Path::new(&entry.path));
        } else {
            self.apply(&entry.path);
        }
    }

    fn apply(&self, path: &str) {
        util::spawn_argv(&[&script(), "set", path, "--mode", self.mode_name()]);
        self.search.set_text("");
        self.close();
    }

    fn random(&self) {
        let images: Vec<String> = self.shown.borrow().iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
        if images.is_empty() {
            return;
        }
        let i = glib::random_int_range(0, images.len() as i32) as usize;
        self.apply(&images[i]);
    }

    // ---- keyboard -----------------------------------------------------------------

    fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use glib::Propagation::{Proceed, Stop};
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let editing = self.address_stack.visible_child_name().as_deref() == Some("entry");
        if editing {
            match key {
                gdk::Key::Escape => self.edit_address(false),
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    let text = self.address.text();
                    self.navigate(Path::new(if text.is_empty() { "/" } else { text.as_str() }));
                    self.edit_address(false);
                }
                _ => return Proceed,
            }
            return Stop;
        }
        let in_search = self.search.has_focus() || self.search.focus_child().is_some();
        let typed = !self.search.text().is_empty();
        match key {
            gdk::Key::Escape if typed => {
                self.search.set_text("");
                return Stop;
            }
            gdk::Key::Escape => return Proceed,
            gdk::Key::v | gdk::Key::V if ctrl => self.paste(in_search),
            gdk::Key::Up if alt => self.up(),
            gdk::Key::Left if alt => self.back(),
            gdk::Key::Right if alt => self.forward(),
            gdk::Key::Left | gdk::Key::Right | gdk::Key::Home | gdk::Key::End if in_search && typed => return Proceed,
            gdk::Key::Left => self.move_current(-1),
            gdk::Key::Right => self.move_current(1),
            gdk::Key::Up => self.move_current(-i64::from(COLUMNS)),
            gdk::Key::Down => self.move_current(i64::from(COLUMNS)),
            gdk::Key::Page_Up => self.move_current(-i64::from(COLUMNS * 3)),
            gdk::Key::Page_Down => self.move_current(i64::from(COLUMNS * 3)),
            gdk::Key::Home => self.set_current(0),
            gdk::Key::End => {
                let last = self.shown.borrow().len().saturating_sub(1) as u32;
                self.set_current(last);
                self.grid.scroll_to(last, gtk::ListScrollFlags::NONE, None);
            }
            gdk::Key::Return | gdk::Key::KP_Enter => self.activate(self.current.get()),
            gdk::Key::l | gdk::Key::L if ctrl => self.edit_address(true),
            _ if in_search => return Proceed,
            gdk::Key::BackSpace => {
                let mut text = self.search.text().to_string();
                text.pop();
                self.focus_search(&text);
            }
            gdk::Key::slash => {
                self.search.grab_focus_without_selecting();
            }
            _ => match key.to_unicode().filter(|c| !c.is_control()) {
                Some(c) if !ctrl && !alt => {
                    let text = format!("{}{c}", self.search.text());
                    self.focus_search(&text);
                }
                _ => return Proceed,
            },
        }
        Stop
    }

    fn focus_search(&self, text: &str) {
        self.search.set_text(text);
        self.search.grab_focus_without_selecting();
        self.search.set_position(-1);
    }

    /// Ctrl+V: a copied file or folder opens its folder, other text goes to search.
    fn paste(&self, in_search: bool) {
        let Some(display) = gdk::Display::default() else { return };
        let search = self.search.clone();
        let w = self.me.borrow().clone();
        display.clipboard().read_text_async(gio::Cancellable::NONE, move |text| {
            let Some(text) = text.ok().flatten() else { return };
            let first = text.lines().next().unwrap_or_default().trim().to_owned();
            let path = if first.starts_with("file://") {
                glib::filename_from_uri(&first).ok().map(|(p, _)| p)
            } else {
                Some(PathBuf::from(&first)).filter(|p| p.is_absolute())
            };
            if let (Some(path), Some(s)) = (path.filter(|p| p.exists()), w.upgrade()) {
                s.navigate(&path);
            } else if in_search {
                let mut pos = search.position();
                search.insert_text(&text, &mut pos);
                search.set_position(pos);
            }
        });
    }
}

fn icon_button(icon: &str, class: &str) -> gtk::Button {
    gtk::Button::builder().child(&util::icon(icon)).focus_on_click(false).css_classes([class]).build()
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on { widget.add_css_class(class) } else { widget.remove_css_class(class) }
}

/// By path: the service's PATH has no ~/.local/bin.
fn script() -> String {
    glib::home_dir().join(".local/bin/yamato-wallpaper").to_string_lossy().into_owned()
}

fn default_dir() -> PathBuf {
    pictures().join("Wallpapers")
}

fn pictures() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures"))
}

fn ii_config() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(glib::user_config_dir().join("illogical-impulse/config.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn current_wallpaper() -> Option<String> {
    ii_config()?["background"]["wallpaperPath"].as_str().map(str::to_owned)
}

fn colors_path() -> PathBuf {
    util::state_dir().with_file_name("quickshell/user/generated/colors.json")
}

/// ii's quick folders; `None` is the "---" separator.
fn places() -> Vec<(&'static str, &'static str, Option<PathBuf>)> {
    let special = |d| glib::user_special_dir(d);
    let mut places = vec![
        ("home", "Home", Some(glib::home_dir())),
        ("docs", "Documents", special(glib::UserDirectory::Documents)),
        ("download", "Downloads", special(glib::UserDirectory::Downloads)),
        ("image", "Pictures", Some(pictures())),
        ("movie", "Videos", special(glib::UserDirectory::Videos)),
        ("", "---", None),
        ("wallpaper", "Wallpapers", Some(default_dir())),
    ];
    if ii_config().is_some_and(|c| c["policies"]["weeb"] == 1) {
        places.push(("favorite", "Homework", Some(pictures().join("homework"))));
    }
    places
}

fn normalize(path: &Path) -> PathBuf {
    path.components().collect()
}

/// `(label, target)` per breadcrumb button: "/" first, then each component.
fn crumb_parts(path: &Path) -> Vec<(String, PathBuf)> {
    let mut parts = vec![("/".to_owned(), PathBuf::from("/"))];
    let mut at = PathBuf::from("/");
    for c in path.components().skip(1) {
        at.push(c);
        parts.push((c.as_os_str().to_string_lossy().into_owned(), at.clone()));
    }
    parts
}

/// FolderListModel's filter `*a*b*.ext`: the words in order, case-insensitive.
fn matches(query: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    let mut rest = name.as_str();
    for word in query.split_whitespace() {
        match rest.find(word) {
            Some(i) => rest = &rest[i + word.len()..],
            None => return false,
        }
    }
    true
}

/// The folder as ii's FolderListModel shows it: no hidden entries, folders first,
/// then images newest first.
fn list(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<(Entry, SystemTime)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let meta = std::fs::metadata(&path).ok()?;
            let is_dir = meta.is_dir();
            if !is_dir {
                let ext = path.extension()?.to_string_lossy().to_lowercase();
                if !EXTENSIONS.contains(&ext.as_str()) {
                    return None;
                }
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((Entry { path: path.to_string_lossy().into_owned(), name, is_dir }, mtime))
        })
        .collect();
    entries.sort_by(|(a, at), (b, bt)| b.is_dir.cmp(&a.is_dir).then(bt.cmp(at)));
    entries.into_iter().map(|(e, _)| e).collect()
}

/// DirectoryIcon.qml: the XDG folders get their own icons.
fn folder_icon(entry: &Entry) -> String {
    let path = Path::new(&entry.path);
    let xdg = [
        glib::UserDirectory::Documents,
        glib::UserDirectory::Downloads,
        glib::UserDirectory::Music,
        glib::UserDirectory::Pictures,
        glib::UserDirectory::Videos,
    ];
    if xdg.into_iter().any(|d| glib::user_special_dir(d).as_deref() == Some(path)) {
        format!("folder-{}", entry.name.to_lowercase())
    } else {
        "inode-directory".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_words_in_order() {
        assert!(matches("", "a.png"));
        assert!(matches("sun", "Sunset-Beach.JPG"));
        assert!(matches("sun beach", "sunset-beach.jpg"));
        assert!(!matches("beach sun", "sunset-beach.jpg"));
        assert!(!matches("moon", "sunset.jpg"));
    }

    #[test]
    fn breadcrumb_targets() {
        let parts = crumb_parts(Path::new("/home/user/Pictures"));
        let labels: Vec<&str> = parts.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["/", "home", "user", "Pictures"]);
        assert_eq!(parts[2].1, Path::new("/home/user"));
        assert_eq!(crumb_parts(Path::new("/")).len(), 1);
    }
}
