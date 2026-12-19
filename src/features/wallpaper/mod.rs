//! The "wallpaper" panel (Ctrl+Super+T), quickshell ii's wallpaper selector
//! (WallpaperSelectorContent.qml): quick folders on the left, an address bar, a
//! grid of thumbnails and a floating toolbar with search. Space or a secondary
//! click previews a picture before applying it through `yamato-wallpaper set`.
//!
//! Two workers use freedesktop thumbnails for large directories and larger
//! images for collections of up to four prints. Textures live while open.

pub(super) mod thumbs;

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
/// Normal tile height. Small image-only collections use two wider columns.
const CELL_HEIGHT: i32 = 193;
const WIDE_HEIGHT: i32 = 246;
const EXTENSIONS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "avif", "bmp", "svg"];

pub fn init(shell: &Shell) {
    let s = shell.clone();
    shell.style().connect_changed(move |_| {
        // Drop any cached album posters from the previous style.
        if let Some(album) = s.get::<Album>() {
            album.posters.borrow_mut().clear();
        }
        glib::ControlFlow::Continue
    });
    shell.register_panel("wallpaper", build);
    shell.register_command("background", "[still|live|selected STYLE FILE]  current theme wallpaper", |s, args| {
        let style = s.style();
        match args {
            [] => {
                let meta = style.meta();
                if meta.live() { Ok("live".into()) }
                else { Ok(meta.background().unwrap_or_default().display().to_string()) }
            }
            [cmd] if cmd == "still" => Ok(style.meta().background().unwrap_or_default().display().to_string()),
            [cmd] if cmd == "live" => style.remember(&style.current(), None).map(|_| "live".into()),
            [cmd, name] if cmd == "begin" && *name == style.current() => {
                crate::style::cancel_background_job();
                Ok(String::new())
            }
            [cmd, name, path] if cmd == "selected" => style.remember(name, Some(Path::new(path))).map(|_| String::new()),
            _ => Err("usage: background [still|live|selected STYLE FILE]".into()),
        }
    });
}

pub(super) fn collection(shell: &Shell) -> PathBuf {
    shell.style().meta().wallpaper.as_deref()
        .and_then(Path::parent)
        .filter(|p| p.ends_with("walls") && p.is_dir())
        .map_or_else(default_dir, Path::to_owned)
}

// The settings cover and gallery share the first frame of the current
// album. Hold only small posters, never full originals or live widgets.
struct Album {
    dir: PathBuf,
    listing: std::cell::OnceCell<(SystemTime, Vec<Entry>)>,
    posters: RefCell<HashMap<PathBuf, Poster>>,
}

#[allow(dead_code)]
struct Poster {
    modified: SystemTime,
    image: gdk::Texture,
    swatch: gdk::Texture,
}

pub(super) fn poster(shell: &Shell, path: &Path, small: bool) -> Option<gdk::Texture> {
    let album = shell.get::<Album>()?;
    let real = path.canonicalize().ok()?;
    let posters = album.posters.borrow();
    let poster = posters.get(&real)?;
    if real.metadata().ok()?.modified().ok()? != poster.modified { return None; }
    Some(if small { poster.swatch.clone() } else { poster.image.clone() })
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
    playing: gtk::Label,
    active: gtk::Label,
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
    listing: RefCell<Vec<Rc<Entry>>>,
    shown: RefCell<Vec<Rc<Entry>>>,
    model: gtk::StringList,
    current: Cell<u32>,
    items: RefCell<Vec<Rc<Item>>>,
    textures: RefCell<HashMap<String, gdk::Texture>>,
    failed: RefCell<HashSet<String>>,
    thumbs: thumbs::Loader,
    loading: Cell<bool>,
    empty: gtk::Label,
    preview: gtk::Revealer,
    large: gtk::Stack,
    spectrum: gtk::Overlay,
    shell: Shell,
    apply_preview: gtk::Button,
    caption: gtk::Label,
    decoding: Cell<bool>,
    preview_path: RefCell<Option<String>>,
    pending: RefCell<HashSet<String>>,
    completed: Cell<usize>,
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

    // Left: "Pick a wallpaper" and the quick folders.
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(false).css_classes(["wps-side"]).build();
    side.append(&gtk::Label::builder().label(t!("Wallpaper")).xalign(0.0).css_classes(["wps-title"]).build());
    let live = gtk::Button::builder().label(t!("Live background")).css_classes(["wps-place", "wps-live"]).build();
    side.append(&live);
    let places_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["wps-places"]).build();
    side.append(&gtk::ScrolledWindow::builder().child(&places_box).vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).build());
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
    edit.set_tooltip_text(Some(t!("Edit the path")));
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
    let empty = gtk::Label::builder().can_target(false).css_classes(["dim", "wps-empty"]).build();
    region.add_overlay(&empty);
    let progress = gtk::ProgressBar::builder().valign(gtk::Align::Start).visible(false).css_classes(["wps-progress"]).build();
    region.add_overlay(&progress);

    let toolbar = gtk::Box::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .css_classes(["wps-toolbar"])
        .build();
    let picker = icon_button("open_in_new", "wps-tool");
    picker.set_tooltip_text(Some(t!("Choose a file")));
    let random = icon_button("ifl", "wps-tool");
    random.set_tooltip_text(Some(t!("Random wallpaper from this folder")));
    let inspect = icon_button("fullscreen", "wps-tool");
    inspect.set_tooltip_text(Some(t!("Preview · Space or right click")));
    let konachan = icon_button("cloud_download", "wps-tool");
    konachan.set_tooltip_text(Some(t!("Random wallpaper from Konachan")));
    let mode_button = icon_button("dark_mode", "wps-tool");
    mode_button.set_tooltip_text(Some(t!("Light or dark ii palette")));
    let mode = mode_button.child().and_downcast::<gtk::Label>().expect("icon label");
    let search = gtk::Entry::builder().placeholder_text(t!("Search wallpapers")).css_classes(["wps-search"]).build();
    let close = icon_button("close", "wps-tool");
    close.set_tooltip_text(Some(t!("Close the gallery")));
    for w in [picker.upcast_ref::<gtk::Widget>(), random.upcast_ref(), konachan.upcast_ref(), mode_button.upcast_ref(), inspect.upcast_ref(), search.upcast_ref(), close.upcast_ref()] {
        toolbar.append(w);
    }
    region.add_overlay(&toolbar);
    let large = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(190)
        .vexpand(true)
        .build();
    for slot in ["a", "b"] {
        let print = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).build();
        large.add_named(&print, Some(slot));
    }
    // Drop the previous preview texture as soon as the crossfade ends.
    large.connect_transition_running_notify(|stack| {
        if stack.is_transition_running() { return; }
        let other = if stack.visible_child_name().as_deref() == Some("a") { "b" } else { "a" };
        if let Some(print) = stack.child_by_name(other).and_downcast::<gtk::Picture>() {
            print.set_paintable(gdk::Paintable::NONE);
        }
    });
    let caption = gtk::Label::builder().hexpand(true).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    let strip = gtk::Box::builder().spacing(8).build();
    let leave = icon_button("grid_view", "wps-tool");
    let prev = icon_button("chevron_left", "wps-tool");
    let next = icon_button("chevron_right", "wps-tool");
    let apply = gtk::Button::builder().label(t!("Apply")).css_classes(["chip", "wps-apply"]).build();
    leave.set_tooltip_text(Some(t!("Back to the gallery · Esc")));
    prev.set_tooltip_text(Some(t!("Previous · ←")));
    next.set_tooltip_text(Some(t!("Next · →")));
    for w in [leave.upcast_ref::<gtk::Widget>(), prev.upcast_ref(), caption.upcast_ref(), next.upcast_ref(), apply.upcast_ref()] {
        strip.append(w);
    }
    let viewer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).css_classes(["wps-preview"]).build();
    let stage = gtk::Overlay::builder().child(&large).vexpand(true).overflow(gtk::Overflow::Hidden).build();
    let spectrum = gtk::Overlay::builder().can_target(false).build();
    stage.add_overlay(&spectrum);
    viewer.append(&stage);
    viewer.append(&strip);
    let preview = gtk::Revealer::builder()
        .can_target(false)
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(150)
        .child(&viewer)
        .build();
    region.add_overlay(&preview);
    main.append(&region);
    root.append(&main);

    let panel = Panel::new(shell, "wallpaper", Placement::TopCenter, Reveal::Down, &root);
    let s = shell.clone();
    live.connect_clicked(move |_| {
        if let Err(e) = s.run_command(&["background".into(), "live".into()]) {
            log::warn!("wallpaper: {e}");
        } else { let _ = s.close_panel("wallpaper"); }
    });

    let (thumbs, results) = thumbs::Loader::new();
    let start = collection(shell);
    let state = Rc::new(State {
        me: Default::default(),
        panel: RefCell::new(Some(panel.clone())),
        dir: RefCell::new(start.clone()),
        history: Default::default(),
        history_at: Cell::new(0),
        crumb: RefCell::new(start.clone()),
        listing: Default::default(),
        shown: Default::default(),
        model,
        current: Cell::new(0),
        items: Default::default(),
        textures: Default::default(),
        failed: Default::default(),
        thumbs,
        loading: Cell::new(false),
        empty,
        preview,
        large,
        spectrum,
        shell: shell.clone(),
        apply_preview: apply.clone(),
        caption,
        decoding: Cell::new(false),
        preview_path: RefCell::default(),
        pending: RefCell::default(),
        completed: Cell::new(0),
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
    state.history.borrow_mut().push(start.clone());
    let previous = RefCell::new(start);
    let w = Rc::downgrade(&state);
    inspect.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() { s.preview_current(); }
    });
    let w = Rc::downgrade(&state);
    leave.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() { s.hide_preview(); }
    });
    for (button, delta) in [(prev, -1), (next, 1)] {
        let w = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() { s.step_preview(delta); }
        });
    }
    let w = Rc::downgrade(&state);
    apply.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() { s.activate(s.current.get()); }
    });

    for (icon, name, path) in places() {
        if path.is_none() && !icon.is_empty() { continue; }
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
            item.pos.set(u32::MAX);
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
    focus.connect_enter(move |_| s.set_placeholder_text(Some(t!("Search wallpapers"))));
    let s = search.clone();
    focus.connect_leave(move |_| s.set_placeholder_text(Some(t!("Press / to search"))));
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
    let desktop = shell.clone();
    panel.connect_opened(move || {
        let meta = desktop.style().meta();
        live.set_visible(meta.has_live());
        super::power::set_class(&live, "toggled", meta.live());
        let monitor = desktop.focused_monitor();
        let size = monitor.as_ref().map(|m| m.geometry());
        root.set_size_request(
            size.map_or(WIDTH, |r| (r.width() - 48).clamp(480, WIDTH)),
            size.map_or(HEIGHT, |r| (r.height() - 100).clamp(320, HEIGHT)),
        );
        s.dark.set(super::sidebar_right::toggles::is_dark(&colors_path()));
        s.show_mode();
        let output = monitor.and_then(|m| m.connector());
        *s.wallpaper.borrow_mut() = crate::style::displayed_image(output.as_deref())
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(current_wallpaper)
            .unwrap_or_default();
        s.edit_address(false);
        // This panel survives a style change. Follow a different collection
        // while preserving folder navigation when reopening the same style.
        let album = collection(&desktop);
        if *previous.borrow() != album {
            previous.replace(album.clone());
            s.search.set_text("");
            if *s.dir.borrow() != album && album.is_dir() {
                s.navigate(&album);
            } else {
                s.load();
            }
        } else {
            s.load();
        }
        s.search.grab_focus();
    });
    let w = Rc::downgrade(&state);
    panel.connect_closed(move || {
        let Some(s) = w.upgrade() else { return };
        s.load_gen.set(s.load_gen.get().wrapping_add(1));
        s.loading.set(true);
    });
    let w = Rc::downgrade(&state);
    panel.connect_hidden(move || {
        if let Some(s) = w.upgrade() { s.reset(); }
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
        self.load();
    }

    fn reset(&self) {
        self.hide_preview();
        self.loading.set(true);
        self.model.splice(0, self.model.n_items(), &[]);
        self.listing.borrow_mut().clear();
        self.shown.borrow_mut().clear();
        self.textures.borrow_mut().clear();
        self.failed.borrow_mut().clear();
        self.pending.borrow_mut().clear();
        self.completed.set(0);
        self.progress.set_visible(false);
        self.empty.set_visible(false);
    }

    /// Re-reads the folder off the main thread and redraws the address bar and quick folders.
    fn load(&self) {
        self.reset();
        let dir = self.dir.borrow().clone();
        self.show_crumbs();
        for (path, button, glyph) in self.places.borrow().iter() {
            let on = path.as_deref() == Some(dir.as_path());
            set_class(button, "toggled", on);
            set_class(glyph, "fill", on);
        }
        let generation = self.load_gen.get().wrapping_add(1);
        self.load_gen.set(generation);
        if let Some(album) = self.shell.get::<Album>().filter(|album| album.dir == dir)
            && let Some((stamp, entries)) = album.listing.get()
            && dir.metadata().and_then(|m| m.modified()).is_ok_and(|t| t == *stamp)
        {
            self.show_entries(entries.clone());
            return;
        }
        let weak = self.me.borrow().clone();
        gtk::glib::spawn_future_local(async move {
            let entries = gio::spawn_blocking(move || list(&dir)).await.ok().flatten();
            let Some(s) = weak.upgrade().filter(|s| s.load_gen.get() == generation) else { return };
            let Some(entries) = entries else {
                s.empty.set_label(t!("Could not read the folder. Pick another one."));
                s.empty.set_visible(true);
                return;
            };
            s.show_entries(entries);
        });
    }

    fn show_entries(&self, entries: Vec<Entry>) {
        let columns = if entries.len() <= 4 && entries.iter().all(|e| !e.is_dir) { 2 } else { COLUMNS };
        self.grid.set_min_columns(columns);
        self.grid.set_max_columns(columns);
        *self.listing.borrow_mut() = entries.into_iter().map(Rc::new).collect();
        self.loading.set(false);
        self.refilter();
    }

    fn refilter(&self) {
        if self.loading.get() { return; }
        self.hide_preview();
        let query = self.search.text().trim().to_lowercase();
        let shown: Vec<_> = self.listing.borrow().iter()
            .filter(|e| query.is_empty() || matches(&query, &e.name)).cloned().collect();
        let current = shown.iter().position(|e| e.path == *self.wallpaper.borrow()).unwrap_or(0) as u32;
        self.current.set(current);
        self.empty.set_label(if query.is_empty() {
            t!("No images in this folder")
        } else {
            t!("Nothing found. Esc clears the search.")
        });
        self.empty.set_visible(shown.is_empty());
        self.shown.replace(shown);
        let entries = self.shown.borrow();
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        self.model.splice(0, self.model.n_items(), &paths);
        if !entries.is_empty() {
            self.grid.scroll_to(current, gtk::ListScrollFlags::NONE, None);
        }
        self.refresh_items();
    }

    fn show_crumbs(&self) {
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        let crumb = self.crumb.borrow().clone();
        let dir = self.dir.borrow().clone();
        let (parts, current) = if let Some(name) = album_name(&dir) {
            (vec![(t!("Styles").into(), crate::style::styles_dir()), (name, dir)], 1)
        } else {
            (crumb_parts(&crumb), crumb_parts(&dir).len() - 1)
        };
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
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .vexpand(true)
            .css_classes(["wps-thumb"])
            .build();
        picture.set_overflow(gtk::Overflow::Hidden);
        let folder = gtk::Image::builder().pixel_size(92).margin_bottom(28).vexpand(true).visible(false).build();
        let name = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .hexpand(true).xalign(0.).single_line_mode(true)
            .css_classes(["wps-name"])
            .build();
        let surface = gtk::Overlay::builder().css_classes(["wps-print"])
            .overflow(gtk::Overflow::Hidden).vexpand(true).hexpand(true).build();
        surface.add_overlay(&picture);
        surface.add_overlay(&folder);
        let line = gtk::Box::builder().spacing(7).css_classes(["wps-caption"]).valign(gtk::Align::End).build();
        let playing = util::icon("graphic_eq");
        let active = util::icon("check_circle");
        active.add_css_class("fill");
        line.append(&playing);
        line.append(&name);
        line.append(&active);
        surface.add_overlay(&line);
        root.append(&surface);
        util::set_pointer(&root);
        let item = Rc::new(Item { root, picture, folder, name, playing, active, pos: Cell::new(u32::MAX), path: Default::default() });

        let hover = gtk::EventControllerMotion::new();
        let (w, i) = (Rc::downgrade(self), Rc::downgrade(&item));
        hover.connect_enter(move |_, _, _| {
            if let (Some(s), Some(i)) = (w.upgrade(), i.upgrade()) && !s.preview.reveals_child() {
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
        let preview = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (w, i) = (Rc::downgrade(self), Rc::downgrade(&item));
        preview.connect_pressed(move |_, _, _, _| {
            if let (Some(s), Some(i)) = (w.upgrade(), i.upgrade()) {
                s.set_current(i.pos.get());
                s.preview_current();
            }
        });
        item.root.add_controller(preview);
        self.items.borrow_mut().push(item.clone());
        item
    }

    fn item_for(&self, list_item: &gtk::ListItem) -> Option<Rc<Item>> {
        let child = list_item.child()?;
        self.items.borrow().iter().find(|i| i.root.upcast_ref::<gtk::Widget>() == &child).cloned()
    }

    fn bind(&self, item: &Item, pos: u32) {
        let Some(entry) = self.shown.borrow().get(pos as usize).cloned() else { return };
        let wide = self.grid.max_columns() == 2;
        item.root.set_height_request(if wide { WIDE_HEIGHT } else { CELL_HEIGHT });
        item.pos.set(pos);
        *item.path.borrow_mut() = entry.path.clone();
        let responsive = super::media::frequency::matches(Path::new(&entry.path));
        item.playing.set_visible(responsive);
        set_class(&item.root, "album", wide);
        if !entry.is_dir && album_name(&self.dir.borrow()).is_some() {
            item.name.set_label(title(&entry.name));
        } else {
            item.name.set_label(&entry.name);
        }
        item.root.set_tooltip_text(if entry.is_dir { None } else if responsive {
            Some(t!("Reacts to sound · Space to preview"))
        } else { Some(t!("Space or right click to preview")) });
        item.picture.set_visible(!entry.is_dir);
        item.folder.set_visible(entry.is_dir);
        if entry.is_dir {
            item.folder.set_icon_name(Some(&folder_icon(&entry)));
            item.picture.set_paintable(gdk::Paintable::NONE);
        } else if let Some(texture) = self.thumbnail(&entry.path) {
            item.picture.set_paintable(Some(&texture));
        } else {
            item.picture.set_paintable(gdk::Paintable::NONE);
            if !self.failed.borrow().contains(&entry.path) {
                self.thumbs.want(&entry.path, wide);
                self.pending.borrow_mut().insert(entry.path.clone());
                self.show_progress();
            }
        }
        self.style_item(item);
    }

    fn thumbnail_done(&self, path: String, outcome: thumbs::Outcome) {
        let wanted = self.thumbs.answered(&path);
        if !self.pending.borrow_mut().remove(&path) { return; }
        if !wanted {
            self.show_progress();
            return;
        }
        self.completed.set(self.completed.get() + 1);
        match outcome {
            thumbs::Outcome::Done(decoded) => {
                let texture = decoded.texture();
                for item in self.items.borrow().iter().filter(|i| *i.path.borrow() == path) {
                    item.picture.set_paintable(Some(&texture));
                }
                {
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
                if self.thumbs.want(&path, self.grid.max_columns() == 2) {
                    self.pending.borrow_mut().insert(path);
                    self.completed.set(self.completed.get() - 1);
                }
            }
        }
        self.show_progress();
    }

    fn show_progress(&self) {
        let done = self.completed.get();
        let pending = self.pending.borrow().len();
        if pending == 0 {
            self.completed.set(0);
            self.progress.set_visible(false);
            return;
        }
        self.progress.set_fraction(done as f64 / (done + pending) as f64);
        self.progress.set_visible(true);
    }

    fn style_item(&self, item: &Item) {
        let current = item.pos.get() == self.current.get();
        let active = !item.path.borrow().is_empty() && *item.path.borrow() == *self.wallpaper.borrow();
        set_class(&item.root, "current", current);
        set_class(&item.root, "active", active);
        item.active.set_visible(active);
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
        if self.current.replace(pos) != pos {
            self.refresh_items();
        }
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

    fn hide_preview(&self) {
        self.spectrum.set_child(gtk::Widget::NONE);
        if self.preview_path.take().is_none() { return; }
        self.preview.set_reveal_child(false);
        self.preview.set_can_target(false);
        for slot in ["a", "b"] {
            if let Some(print) = self.large.child_by_name(slot).and_downcast::<gtk::Picture>() {
                print.set_paintable(gdk::Paintable::NONE);
            }
        }
    }

    fn thumbnail(&self, path: &str) -> Option<gdk::Texture> {
        self.textures.borrow().get(path).cloned().or_else(|| {
            if self.grid.max_columns() == 2 { poster(&self.shell, Path::new(path), false) } else { None }
        })
    }

    fn preview_current(&self) {
        let entries = self.shown.borrow();
        let Some(entry) = entries.get(self.current.get() as usize).filter(|e| !e.is_dir) else { return };
        // The small print is already decoded. Show it during the opening
        // transition until the full preview is ready.
        if !self.preview.reveals_child()
            && let Some(print) = self.large.visible_child().and_downcast::<gtk::Picture>()
            && let Some(thumbnail) = self.thumbnail(&entry.path)
        {
            print.set_paintable(Some(&thumbnail));
        }
        self.preview.set_can_target(true);
        self.preview.set_reveal_child(true);
        self.spectrum.set_child(gtk::Widget::NONE);
        let name = if album_name(&self.dir.borrow()).is_some() { title(&entry.name) } else { &entry.name };
        if let Some(motif) = super::media::frequency::motif(Path::new(&entry.path)) {
            self.caption.set_label(&t!("{}  ·  {}  ·  In time with the music", name, motif));
        } else {
            self.caption.set_label(name);
        }
        self.apply_preview.set_sensitive(false);
        self.preview_path.replace(Some(entry.path.clone()));
        // Coalesce held arrow keys. Only decode the latest request once the
        // current job finishes, and never replace a newer selection with it.
        if self.decoding.replace(true) { return; }
        let mut path = entry.path.clone();
        let weak = self.me.borrow().clone();
        glib::spawn_future_local(async move {
            loop {
                let file = PathBuf::from(&path);
                let image = gio::spawn_blocking(move || thumbs::enlarged(&file)).await.ok().flatten();
                let Some(s) = weak.upgrade() else { return };
                let Some(request) = s.preview_path.borrow().clone() else {
                    s.decoding.set(false);
                    return;
                };
                if request != path {
                    path = request;
                    continue;
                }
                // Never flash an empty surface between two decoded prints.
                let slot = if s.large.visible_child_name().as_deref() == Some("a") { "b" } else { "a" };
                if let Some(print) = s.large.child_by_name(slot).and_downcast::<gtk::Picture>() {
                    let texture = image.map(thumbs::Decoded::texture);
                    print.set_paintable(texture.as_ref());
                    s.large.set_visible_child_name(slot);
                    s.apply_preview.set_sensitive(texture.is_some());
                    if texture.is_some() && super::media::frequency::matches(Path::new(&path)) {
                        s.spectrum.set_child(Some(&super::media::frequency::preview(
                            &s.shell, Path::new(&path), gtk::ContentFit::Contain,
                        )));
                    }
                }
                if !s.apply_preview.is_sensitive() {
                    s.caption.set_label(t!("Could not open the image"));
                }
                s.decoding.set(false);
                return;
            }
        });
    }

    fn step_preview(&self, delta: i64) {
        let entries = self.shown.borrow();
        let n = entries.len() as i64;
        for step in 1..n {
            let pos = (i64::from(self.current.get()) + step * delta).rem_euclid(n);
            if !entries[pos as usize].is_dir {
                self.set_current(pos as u32);
                self.grid.scroll_to(pos as u32, gtk::ListScrollFlags::NONE, None);
                self.preview_current();
                break;
            }
        }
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
        self.close();
        self.search.set_text("");
    }

    fn random(&self) {
        let images: Vec<_> = self.shown.borrow().iter()
            .filter(|e| !e.is_dir && e.path != *self.wallpaper.borrow()).cloned().collect();
        if images.is_empty() {
            return;
        }
        let i = glib::random_int_range(0, images.len() as i32) as usize;
        self.apply(&images[i].path);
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
        if self.preview.reveals_child() {
            match key {
                gdk::Key::Escape | gdk::Key::space => self.hide_preview(),
                gdk::Key::Left | gdk::Key::Up => self.step_preview(-1),
                gdk::Key::Right | gdk::Key::Down => self.step_preview(1),
                gdk::Key::Return | gdk::Key::KP_Enter if self.apply_preview.is_sensitive() => self.activate(self.current.get()),
                _ => {}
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
            gdk::Key::Up => self.move_current(-i64::from(self.grid.max_columns())),
            gdk::Key::Down => self.move_current(i64::from(self.grid.max_columns())),
            gdk::Key::Page_Up => self.move_current(-i64::from(self.grid.max_columns() * 3)),
            gdk::Key::Page_Down => self.move_current(i64::from(self.grid.max_columns() * 3)),
            gdk::Key::Home => self.move_current(-i64::from(u32::MAX)),
            gdk::Key::End => self.move_current(i64::from(u32::MAX)),
            gdk::Key::space if !typed || ctrl => self.preview_current(),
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
        ("home", tc!("folder", "Home"), Some(glib::home_dir())),
        ("docs", t!("Documents"), special(glib::UserDirectory::Documents)),
        ("download", t!("Downloads"), special(glib::UserDirectory::Downloads)),
        ("image", t!("Pictures"), Some(pictures())),
        ("movie", t!("Videos"), special(glib::UserDirectory::Videos)),
        ("", "---", None),
        ("wallpaper", t!("My wallpapers"), Some(default_dir())),
    ];
    for (name, label) in [("akane", "Akane"), ("dmc", "DMC"), ("fuyu", "Fuyu"), ("ii", "ii"),
        ("kami", "Kami"), ("miku", "Miku"), ("nagi", "Nagi"), ("shinigami", "Shinigami"),
        ("sumi", "Sumi"), ("yoru", "Yoru"), ("yuki", "Yuki")] {
        let prints = crate::style::styles_dir().join(name).join("walls");
        if prints.is_dir() { places.push(("landscape", label, Some(prints))); }
    }
    if ii_config().is_some_and(|c| c["policies"]["weeb"] == 1) {
        places.push(("favorite", "Homework", Some(pictures().join("homework"))));
    }
    places
}

pub(super) fn cover(shell: &Shell) -> gtk::Picture {
    let photo = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).can_target(false).build();
    let s = shell.clone();
    let last = Rc::new(RefCell::new(None));
    let last_map = last.clone();
    photo.connect_map(move |photo| {
        let output = s.focused_monitor().and_then(|m| m.connector());
        let meta = s.style().meta();
        let path = if meta.live() { meta.background() } else {
            crate::style::displayed_image(output.as_deref()).or_else(|| meta.background())
        };
        if *last_map.borrow() == path && photo.paintable().is_some() { return; }
        last_map.replace(path.clone());
        if let Some(path) = path {
            if let Some(cached) = poster(&s, &path, false) {
                photo.set_paintable(Some(&cached));
                return;
            }
            photo.set_paintable(gdk::Paintable::NONE);
            let weak = photo.downgrade();
            let (last, expected) = (last_map.clone(), path.clone());
            glib::spawn_future_local(async move {
                let img = gio::spawn_blocking(move || thumbs::preview(&path, true)).await;
                if let (Some(p), Ok(Some(img))) = (weak.upgrade(), img)
                    && p.is_mapped()
                    && last.borrow().as_ref() == Some(&expected) {
                    p.set_paintable(Some(&img.texture()));
                }
            });
        } else {
            photo.set_paintable(gdk::Paintable::NONE);
        }
    });
    photo.connect_unmap(move |photo| {
        photo.set_paintable(gdk::Paintable::NONE);
        last.replace(None);
    });
    photo
}

pub(super) fn title(name: &str) -> &str {
    match name {
        "room.jpg" => t!("Winter evening"),
        "street.jpg" => t!("Snowy street"),
        // A bundled print is named in the catalog; any other file shows its own name.
        _ => crate::i18n::tr_ctx("wallpaper", name.split_once(" - ").map_or(name, |(label, _)| label)),
    }
}

fn album_name(dir: &Path) -> Option<String> {
    let theme = dir.strip_prefix(crate::style::styles_dir()).ok()?;
    if theme.components().count() != 2 || !theme.ends_with("walls") { return None; }
    let name = theme.parent()?.file_name()?.to_str()?;
    Some(match name {
        "dmc" => "DMC".to_owned(),
        "ii" => "ii".to_owned(),
        _ => { let mut chars = name.chars(); format!("{}{}", chars.next()?.to_uppercase(), chars.as_str()) }
    })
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
fn list(dir: &Path) -> Option<Vec<Entry>> {
    let read = std::fs::read_dir(dir).ok()?;
    // awww stores the real path. Resolve a linked styles directory just once
    // per listing while keeping navigation in the user's original folder.
    let real = dir.canonicalize().ok();
    let mut entries: Vec<(Entry, SystemTime)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let mut path = e.path();
            let meta = std::fs::metadata(&path).ok()?;
            let is_dir = meta.is_dir();
            if !is_dir {
                if !meta.is_file() { return None; }
                let ext = path.extension()?.to_string_lossy().to_lowercase();
                if !EXTENSIONS.contains(&ext.as_str()) {
                    return None;
                }
                if e.file_type().is_ok_and(|t| t.is_symlink()) {
                    path = path.canonicalize().ok()?;
                } else if let Some(real) = &real {
                    path = real.join(e.file_name());
                }
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((Entry { path: path.to_string_lossy().into_owned(), name, is_dir }, mtime))
        })
        .collect();
    let album = album_name(dir).is_some();
    entries.sort_by(|(a, at), (b, bt)| b.is_dir.cmp(&a.is_dir)
        .then_with(|| if album { a.name.cmp(&b.name) } else { bt.cmp(at).then_with(|| a.name.cmp(&b.name)) }));
    Some(entries.into_iter().map(|(e, _)| e).collect())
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
    fn awww_selection_survives_the_installed_styles_symlink() {
        let tmp = std::env::temp_dir().join(format!("yamato-wall-{}", glib::uuid_string_random()));
        std::fs::create_dir(&tmp).unwrap();
        let prints = Path::new(env!("CARGO_MANIFEST_DIR")).join("styles/nagi/walls").canonicalize().unwrap();
        let link = tmp.join("prints");
        std::os::unix::fs::symlink(&prints, &link).unwrap();
        let entries = list(&link).unwrap();
        std::fs::remove_file(link).unwrap();
        std::fs::remove_dir(tmp).unwrap();
        assert!(!entries.is_empty());
        assert!(entries.iter().all(|e| Path::new(&e.path).parent() == Some(prints.as_path())));
    }

    #[test]
    fn preview_gallery_contains_the_theme_default() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("styles/nagi");
        let meta: crate::style::Meta = toml::from_str(&std::fs::read_to_string(dir.join("meta.toml")).unwrap()).unwrap();
        let wallpaper = dir.join(meta.wallpaper.unwrap());
        let prints = list(wallpaper.parent().unwrap()).unwrap();
        assert!(prints.iter().any(|p| !p.is_dir && Path::new(&p.path) == wallpaper));
        assert!(prints.iter().filter(|p| !p.is_dir).all(|p| thumbs::enlarged(Path::new(&p.path)).is_some()));
    }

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
