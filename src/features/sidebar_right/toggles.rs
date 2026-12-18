//! ii's Android-style quick toggles: `columns` cells per row, a toggle one or two
//! cells wide. Outside edit mode a toggle takes the first row it fits in and a
//! row's spare cells widen its toggles, so no row ends in a hole; in edit mode
//! rows are packed in order, as ii does. Expanded toggles show a name and a status; one
//! with a second action (right click) keeps its background and lights only the icon.
//! Edit mode works as in ii: left click enables or disables, right click changes
//! the size, the wheel swaps neighbours. The default layout is ii's own config.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, gio, glib, pango, prelude::*};
use serde::{Deserialize, Serialize};

use super::Store;
use crate::app::Shell;
use crate::features::audio::pulse::{Audio, AudioState};
use crate::features::network::{Link, NetState, Network};
use crate::features::power::{Power, set_class};
use crate::features::quick;
use crate::niri::Backend;
use crate::util::{self, Subscribers};

const SPACING: i32 = 6;
const PADDING: i32 = 6;
const HEIGHT: i32 = 56;
/// What yamato can run; ii's other toggles (keep awake, anti-flashbang, music
/// recognition, screen snip…) are left out of the grid and of edit mode.
const SUPPORTED: [&str; 11] = [
    "network",
    "bluetooth",
    "idleInhibitor",
    "nightLight",
    "gameMode",
    "cloudflareWarp",
    "audio",
    "mic",
    "darkMode",
    "powerProfile",
    "notifications",
];

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default = "one")]
    pub size: u8,
}

fn one() -> u8 {
    1
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Layout {
    pub columns: u8,
    pub toggles: Vec<Entry>,
}

impl Layout {
    /// ii's `sidebar.quickToggles.android` from its config, else its default order.
    fn from_ii() -> Layout {
        let path = glib::user_config_dir().join("illogical-impulse/config.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| serde_json::from_value(v["sidebar"]["quickToggles"]["android"].clone()).ok())
            .unwrap_or_else(|| Layout {
                columns: 5,
                toggles: [
                    ("network", 2),
                    ("bluetooth", 2),
                    ("idleInhibitor", 1),
                    ("nightLight", 2),
                    ("gameMode", 1),
                    ("antiFlashbang", 1),
                    ("musicRecognition", 1),
                    ("cloudflareWarp", 1),
                    ("audio", 1),
                    ("darkMode", 1),
                    ("powerProfile", 1),
                ]
                .iter()
                .map(|&(kind, size)| Entry { kind: kind.into(), size })
                .collect(),
            })
    }
}

/// One toggle button.
struct Tile {
    button: gtk::Button,
    icon_box: gtk::Box,
    icon: gtk::Label,
    name: gtk::Label,
    status: gtk::Label,
    main: RefCell<Option<Rc<dyn Fn()>>>,
    alt: RefCell<Option<Rc<dyn Fn()>>>,
    refresh: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Tile {
    fn new(name: &str) -> Rc<Tile> {
        let icon = util::icon("toggle_off");
        icon.add_css_class("sbr-toggle-glyph");
        let icon_box = gtk::Box::builder()
            .css_classes(["sbr-toggle-icon"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        icon.set_hexpand(true);
        icon_box.append(&icon);
        let name = gtk::Label::builder()
            .label(name)
            .css_classes(["sbr-toggle-name"])
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let status = gtk::Label::builder()
            .css_classes(["sbr-toggle-status"])
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sbr-toggle-text"])
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        text.append(&name);
        text.append(&status);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&icon_box);
        row.append(&text);
        let button = gtk::Button::builder().child(&row).css_classes(["sbr-toggle"]).build();
        Rc::new(Tile {
            button,
            icon_box,
            icon,
            name,
            status,
            main: RefCell::default(),
            alt: RefCell::default(),
            refresh: RefCell::default(),
        })
    }

    fn set(&self, on: bool, icon: &str, status: &str) {
        if self.button.has_css_class("on") == on
            && self.icon.label().as_str() == icon
            && self.status.label().as_str() == status
        {
            return;
        }
        set_class(&self.button, "on", on);
        set_class(&self.icon, "fill", on);
        self.icon.set_label(icon);
        self.status.set_label(status);
        self.button
            .set_tooltip_text(Some(&format!("{} | {}", self.name.label(), status)));
    }

    /// For a toggle whose service is missing: drawn, dimmed, inert.
    fn unavailable(&self, icon: &str, why: &str) {
        self.set(false, icon, why);
        self.button.add_css_class("unavailable");
    }

    fn set_size(&self, size: u8, cell: i32) {
        let expanded = size > 1;
        set_class(&self.button, "expanded", expanded);
        self.name.parent().inspect(|t| t.set_visible(expanded));
        let size = i32::from(size);
        self.button.set_size_request(size * cell + SPACING * (size - 1), HEIGHT);
        self.icon_box.set_hexpand(!expanded);
    }

    fn on_main(&self, f: impl Fn() + 'static) {
        self.main.replace(Some(Rc::new(f)));
    }

    fn on_alt(&self, f: impl Fn() + 'static) {
        self.alt.replace(Some(Rc::new(f)));
        self.button.add_css_class("alt");
    }

    fn on_refresh(&self, f: impl Fn() + 'static) -> Rc<dyn Fn()> {
        let f: Rc<dyn Fn()> = Rc::new(f);
        self.refresh.replace(Some(f.clone()));
        f
    }
}

pub struct QuickPanel {
    root: gtk::Box,
    grid: gtk::Grid,
    unused: gtk::FlowBox,
    unused_title: gtk::Label,
    store: Rc<Store>,
    layout: RefCell<Layout>,
    tiles: Vec<(String, Rc<Tile>)>,
    edit: Cell<bool>,
    edit_changed: Subscribers<bool>,
}

impl QuickPanel {
    pub fn new(shell: &Shell, store: &Rc<Store>) -> Rc<Self> {
        let layout = store.0.borrow().toggles.clone().unwrap_or_else(Layout::from_ii);
        let grid = gtk::Grid::builder()
            .css_classes(["sbr-toggles-grid"])
            .row_spacing(SPACING)
            .column_spacing(SPACING)
            .halign(gtk::Align::Start)
            .build();
        let unused_title = gtk::Label::builder()
            .label(t!("Hidden"))
            .css_classes(["sbr-toggles-unused-title"])
            .xalign(0.0)
            .visible(false)
            .build();
        let unused = gtk::FlowBox::builder()
            .css_classes(["sbr-toggles-unused"])
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(SPACING as u32)
            .row_spacing(SPACING as u32)
            .max_children_per_line(u32::from(layout.columns.max(1)))
            .min_children_per_line(1)
            .visible(false)
            .build();
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sbr-toggles"])
            .build();
        root.append(&grid);
        root.append(&unused_title);
        root.append(&unused);

        let tiles = SUPPORTED.iter().filter_map(|kind| make(kind, shell).map(|t| (kind.to_string(), t))).collect();
        let panel = Rc::new(QuickPanel {
            root,
            grid,
            unused,
            unused_title,
            store: store.clone(),
            layout: RefCell::new(layout),
            tiles,
            edit: Cell::new(false),
            edit_changed: Subscribers::default(),
        });
        for (kind, tile) in &panel.tiles {
            panel.wire(kind, tile);
        }
        panel.relayout();
        panel
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn editing(&self) -> bool {
        self.edit.get()
    }

    pub fn set_edit(&self, on: bool) {
        if self.edit.replace(on) != on {
            set_class(&self.root, "editing", on);
            self.relayout();
            self.edit_changed.emit(&on);
        }
    }

    pub fn connect_edit(&self, f: impl Fn(bool) + 'static) {
        self.edit_changed.add(move |on| {
            f(*on);
            glib::ControlFlow::Continue
        });
    }

    pub fn refresh(&self) {
        for (_, tile) in &self.tiles {
            if tile.button.parent().is_none() {
                continue;
            }
            let f = tile.refresh.borrow().clone();
            if let Some(f) = f {
                f();
            }
        }
    }

    fn cell(&self) -> i32 {
        let cols = i32::from(self.layout.borrow().columns.max(1));
        (super::WIDTH - PADDING * 2 - SPACING * (cols - 1)) / cols
    }

    fn tile(&self, kind: &str) -> Option<&Rc<Tile>> {
        self.tiles.iter().find(|(k, _)| k == kind).map(|(_, t)| t)
    }

    /// Packs the enabled toggles row by row; in edit mode the rest go below.
    fn relayout(&self) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        self.unused.remove_all();
        let layout = self.layout.borrow().clone();
        let (cols, cell, edit) = (layout.columns.max(1), self.cell(), self.edit.get());
        let tiles: Vec<_> = layout.toggles.iter().filter_map(|e| Some((self.tile(&e.kind)?, e.size))).collect();
        let sizes: Vec<u8> = tiles.iter().map(|t| t.1).collect();
        for ((tile, _), (col, row, size)) in tiles.iter().zip(pack(&sizes, cols, !edit)) {
            tile.set_size(size, cell);
            self.grid.attach(&tile.button, i32::from(col), row, i32::from(size), 1);
        }
        let mut any_unused = false;
        for (kind, tile) in &self.tiles {
            if edit && !layout.toggles.iter().any(|e| &e.kind == kind) {
                tile.set_size(1, cell);
                self.unused.append(&tile.button);
                any_unused = true;
            }
        }
        self.unused.set_visible(any_unused);
        self.unused_title.set_visible(any_unused);
    }

    fn change(&self, f: impl FnOnce(&mut Layout)) {
        f(&mut self.layout.borrow_mut());
        let layout = self.layout.borrow().clone();
        self.store.update(|s| s.toggles = Some(layout));
        self.relayout();
    }

    fn wire(self: &Rc<Self>, kind: &str, tile: &Rc<Tile>) {
        let weak = Rc::downgrade(self);
        let (k, t) = (kind.to_owned(), Rc::downgrade(tile));
        tile.button.connect_clicked(move |_| {
            let (Some(panel), Some(tile)) = (weak.upgrade(), t.upgrade()) else { return };
            if panel.edit.get() {
                panel.change(|l| match l.toggles.iter().position(|e| e.kind == k) {
                    Some(i) => {
                        l.toggles.remove(i);
                    }
                    None => l.toggles.push(Entry { kind: k.clone(), size: 1 }),
                });
            } else if !tile.button.has_css_class("unavailable") {
                let f = tile.main.borrow().clone();
                if let Some(f) = f {
                    f();
                }
            }
        });

        let right = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        let (k, t) = (kind.to_owned(), Rc::downgrade(tile));
        right.connect_released(move |_, _, _, _| {
            let (Some(panel), Some(tile)) = (weak.upgrade(), t.upgrade()) else { return };
            if panel.edit.get() {
                panel.change(|l| {
                    if let Some(e) = l.toggles.iter_mut().find(|e| e.kind == k) {
                        e.size = if e.size > 1 { 1 } else { 2 };
                    }
                });
            } else {
                let f = tile.alt.borrow().clone();
                if let Some(f) = f {
                    f();
                }
            }
        });
        tile.button.add_controller(right);

        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        let weak = Rc::downgrade(self);
        let k = kind.to_owned();
        scroll.connect_scroll(move |_, _, dy| {
            let Some(panel) = weak.upgrade().filter(|p| p.edit.get()) else {
                return glib::Propagation::Proceed;
            };
            panel.change(|l| {
                let Some(i) = l.toggles.iter().position(|e| e.kind == k) else { return };
                let j = if dy > 0.0 { i + 1 } else { i.wrapping_sub(1) };
                if j < l.toggles.len() {
                    l.toggles.swap(i, j);
                }
            });
            glib::Propagation::Stop
        });
        tile.button.add_controller(scroll);
    }
}

/// Where each toggle goes: (column, row, size), in the order given. In order, a
/// toggle that does not fit starts a new row; `fill` puts it in the first row it
/// fits in and hands each row's spare cells out over its toggles, one each in turn.
fn pack(sizes: &[u8], cols: u8, fill: bool) -> Vec<(u8, i32, u8)> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut out: Vec<u8> = sizes.iter().map(|s| (*s).clamp(1, cols)).collect();
    for (i, &size) in out.iter().enumerate() {
        let used = |row: &Vec<usize>| row.iter().map(|&j| out[j]).sum::<u8>();
        let fits = |row: &Vec<usize>| used(row) + size <= cols;
        let at = if fill { rows.iter().position(fits) } else { rows.last().filter(|r| fits(r)).map(|_| rows.len() - 1) };
        match at {
            Some(r) => rows[r].push(i),
            None => rows.push(vec![i]),
        }
    }
    if fill {
        for row in &rows {
            let mut spare = cols - row.iter().map(|&j| out[j]).sum::<u8>();
            for &j in row.iter().cycle().take(usize::from(spare)) {
                out[j] += 1;
                spare -= 1;
            }
            debug_assert_eq!(spare, 0);
        }
    }
    let mut placed = vec![(0, 0, 0); sizes.len()];
    for (r, row) in rows.iter().enumerate() {
        let mut col = 0;
        for &j in row {
            placed[j] = (col, r as i32, out[j]);
            col += out[j];
        }
    }
    placed
}

fn make(kind: &str, shell: &Shell) -> Option<Rc<Tile>> {
    let tile = match kind {
        "network" => network(shell),
        "bluetooth" => bluetooth(shell),
        "idleInhibitor" => idle_inhibitor(),
        "nightLight" => night_light(shell),
        "gameMode" => game_mode(shell),
        "cloudflareWarp" => warp()?,
        "audio" => audio(shell),
        "mic" => mic(shell),
        "darkMode" => dark_mode(shell),
        "powerProfile" => power_profile(shell),
        "notifications" => notifications(shell),
        _ => return None,
    };
    Some(tile)
}

/// Keep Awake (Caffeine): an idle inhibitor lock from logind, held as the file
/// descriptor `Inhibit` returns. Closing it releases the lock, and so does yamato's
/// end however it ends (a crash, a restart with `KillMode=process`): no process is
/// left holding it, and the tile shows exactly what yamato holds.
fn idle_inhibitor() -> Rc<Tile> {
    let t = Tile::new(t!("Keep awake"));
    t.set(false, "coffee", t!("Off"));
    let weak = Rc::downgrade(&t);
    t.on_main(idle_action(move |on, hint| {
        if let Some(t) = weak.upgrade() { t.set(on, "coffee", hint); }
    }));
    t
}

pub(crate) fn idle_action(update: impl Fn(bool, &str) + 'static) -> impl Fn() {
    let held = Rc::new(RefCell::new(None::<std::os::fd::OwnedFd>));
    let asking = Rc::new(Cell::new(false));
    let simulated = Cell::new(false);
    let update = Rc::new(update);
    move || {
        if util::is_test() {
            simulated.set(!simulated.get());
            update(simulated.get(), t!("Test mode"));
            return;
        }
        if held.take().is_some() {
            update(false, t!("Off"));
            return;
        }
        if asking.replace(true) { return; }
        update(false, t!("Requesting…"));
        let (h, asking, update) = (held.clone(), asking.clone(), update.clone());
        inhibit_idle(move |fd| {
            asking.set(false);
            match fd {
                Ok(fd) => {
                    h.replace(Some(fd));
                    update(true, t!("On"));
                }
                Err(e) => {
                    log::warn!("keep awake: {e}");
                    update(false, t!("Error"));
                }
            }
        });
    }
}

/// logind's `Inhibit("idle", …, "block")`: the lock lasts while the returned fd is open.
fn inhibit_idle(done: impl FnOnce(Result<std::os::fd::OwnedFd, String>) + 'static) {
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
        let bus = match bus {
            Ok(b) => b,
            Err(e) => return done(Err(e.to_string())),
        };
        let args = ("idle", "yamato", "Keep Awake is on", "block").to_variant();
        bus.call_with_unix_fd_list(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Inhibit",
            Some(&args),
            Some(glib::VariantTy::new("(h)").expect("type")),
            gio::DBusCallFlags::NONE,
            5_000,
            gio::UnixFDList::NONE,
            gio::Cancellable::NONE,
            move |reply| {
                let fd = reply.map_err(|e| e.to_string()).and_then(|(value, fds)| {
                    let index = value.child_value(0).get::<glib::variant::Handle>().map(|h| h.0).unwrap_or(0);
                    let fds = fds.ok_or("logind sent no file descriptor")?;
                    fds.get(index).map_err(|e| e.to_string())
                });
                done(fd);
            },
        );
    });
}

fn network(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Network"));
    let net = shell.get::<Network>();
    let render = {
        let (weak, net) = (Rc::downgrade(&t), net.clone());
        Rc::new(move || {
            let Some(t) = weak.upgrade() else { return };
            let state = net.as_ref().map(|n| n.state()).unwrap_or_default();
            let wifi = state.wireless_enabled.unwrap_or(false);
            let (on, icon, status) = net_look(&state, wifi);
            t.set(on, icon, &status);
        })
    };
    if let Some(net) = &net {
        let weak = Rc::downgrade(&render);
        let btn_w = t.button.downgrade();
        net.subscribe(move |_| {
            let (Some(r), Some(btn)) = (weak.upgrade(), btn_w.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            if btn.is_mapped() {
                r();
            }
            glib::ControlFlow::Continue
        });
    }
    let r_map = render.clone();
    t.button.connect_map(move |_| r_map());
    render();
    t.on_main(move || {
        if let Some(net) = &net {
            let on = net.state().wireless_enabled.unwrap_or(false);
            net.set_wifi_enabled(!on);
        }
    });
    let s = shell.clone();
    t.on_alt(move || open(&s, "network"));
    let keep = render.clone();
    t.on_refresh(move || keep());
    t
}

/// ii's Network.materialSymbol and network name.
fn net_look(state: &NetState, wifi: bool) -> (bool, &'static str, String) {
    let Some(primary) = &state.primary else {
        let icon = if wifi { "signal_wifi_statusbar_not_connected" } else { "signal_wifi_off" };
        return (wifi, icon, t!("No connection").into());
    };
    let name = primary.conn.name.clone();
    match &primary.link {
        Link::Wired { .. } => (true, "lan", name),
        Link::Wifi { strength, .. } => {
            let icon = match strength {
                81.. => "signal_wifi_4_bar",
                61..=80 => "network_wifi_3_bar",
                41..=60 => "network_wifi_2_bar",
                21..=40 => "network_wifi_1_bar",
                _ => "signal_wifi_0_bar",
            };
            (true, icon, name)
        }
        Link::None => (wifi, if wifi { "wifi" } else { "signal_wifi_off" }, name),
    }
}

fn bluetooth(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new("Bluetooth");
    let Some(bt) = shell.get::<crate::features::bluetooth::Bluetooth>() else {
        t.unavailable("bluetooth_disabled", t!("No adapter"));
        return t;
    };
    let weak = Rc::downgrade(&t);
    let render = move |state: &crate::features::bluetooth::State| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !state.available {
            t.unavailable("bluetooth_disabled", t!("No adapter"));
            return glib::ControlFlow::Continue;
        }
        t.button.remove_css_class("unavailable");
        if !state.powered {
            t.set(false, "bluetooth_disabled", t!("Off"));
        } else if let Some(dev) = state.devices.iter().find(|d| d.connected) {
            t.set(true, "bluetooth_connected", &dev.name);
        } else {
            t.set(true, "bluetooth", t!("Not connected"));
        }
        glib::ControlFlow::Continue
    };
    let render = Rc::new(render);
    render(&bt.state());
    let (r_map, bt_map) = (render.clone(), bt.clone());
    t.button.connect_map(move |_| {
        r_map(&bt_map.state());
    });
    let (r_sub, btn_w) = (render.clone(), t.button.downgrade());
    bt.subscribe(move |state| {
        let Some(btn) = btn_w.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        r_sub(state)
    });
    t.on_main(move || {
        let state = bt.state();
        if state.available {
            bt.set_powered(!state.powered, |_| {});
        }
    });
    // Our own panel: blueman-manager also started blueman-applet, a second tray icon.
    let s = shell.clone();
    t.on_alt(move || open(&s, "bluetooth"));
    t
}

fn night_light(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Night light"));
    if glib::find_program_in_path("hyprsunset").is_none() {
        t.unavailable("night_sight_auto", t!("No hyprsunset"));
        return t;
    }
    let weak = Rc::downgrade(&t);
    let refresh = t.on_refresh(move || {
        let weak = weak.clone();
        glib::spawn_future_local(async move {
            let on = gio::spawn_blocking(quick::night_running).await.unwrap_or(false);
            if let Some(t) = weak.upgrade() {
                t.set(on, "night_sight_auto", if on { t!("Auto · on") } else { t!("Auto · off") });
            }
        });
    });
    refresh();
    let (s, w, r) = (shell.clone(), Rc::downgrade(&t), refresh.clone());
    t.on_main(move || {
        let next = w.upgrade().is_some_and(|t| !t.button.has_css_class("on"));
        quick::set_night_light(&s, next);
        // hyprsunset needs a moment to start or exit.
        let r = r.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || r());
    });
    t
}

fn game_mode(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Game mode"));
    if shell.niri().backend() != Backend::Hyprland {
        t.unavailable("gamepad", t!("Hyprland only"));
        return t;
    }
    let weak = Rc::downgrade(&t);
    let refresh = t.on_refresh(move || {
        let weak = weak.clone();
        glib::spawn_future_local(async move {
            let on = gio::spawn_blocking(quick::game_mode).await.unwrap_or(false);
            if let Some(t) = weak.upgrade() {
                t.set(on, "gamepad", if on { t!("On") } else { t!("Off") });
            }
        });
    });
    refresh();
    let (s, w) = (shell.clone(), Rc::downgrade(&t));
    t.on_main(move || {
        let next = w.upgrade().is_some_and(|t| !t.button.has_css_class("on"));
        if let Err(e) = quick::set_game_mode(&s, next) {
            log::warn!("game mode: {e}");
        } else if let Some(t) = w.upgrade() {
            t.set(next, "gamepad", if next { t!("On") } else { t!("Off") });
        }
    });
    t
}

fn warp() -> Option<Rc<Tile>> {
    glib::find_program_in_path("warp-cli")?;
    let t = Tile::new("Cloudflare WARP");
    let weak = Rc::downgrade(&t);
    let refresh = t.on_refresh(move || {
        let weak = weak.clone();
        quick::run(&["warp-cli", "--accept-tos", "status"], move |ok, out| {
            let Some(t) = weak.upgrade() else { return };
            if !ok || out.contains("daemon") {
                t.set(false, "cloud_lock", t!("No connection"));
            } else {
                let on = out.contains("Connected");
                t.set(on, "cloud_lock", if on { tc!("vpn", "Connected") } else { tc!("vpn", "Disconnected") });
            }
        });
    });
    refresh();
    let weak = Rc::downgrade(&t);
    t.on_main(move || {
        let Some(t) = weak.upgrade() else { return };
        let verb = if t.button.has_css_class("on") { "disconnect" } else { "connect" };
        let r = refresh.clone();
        quick::run(&["warp-cli", "--accept-tos", verb], move |_, _| r());
    });
    Some(t)
}

fn audio(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Sound output"));
    let Some(audio) = shell.get::<Audio>() else {
        t.unavailable("volume_off", t!("No audio"));
        return t;
    };
    let weak = Rc::downgrade(&t);
    let render = move |state: &AudioState| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        let muted = state.sink().is_none_or(|s| s.mute);
        t.set(!muted, if muted { "volume_off" } else { "volume_up" }, if muted { t!("Muted") } else { t!("On") });
        glib::ControlFlow::Continue
    };
    let render = Rc::new(render);
    render(&audio.state());
    let (r_map, a_map) = (render.clone(), audio.clone());
    t.button.connect_map(move |_| {
        r_map(&a_map.state());
    });
    let (r_sub, btn_w) = (render.clone(), t.button.downgrade());
    audio.connect_changed(move |state| {
        let Some(btn) = btn_w.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        r_sub(state)
    });
    t.on_main(move || {
        if let Some(sink) = audio.state().sink() {
            audio.set_sink_mute(&sink.name, !sink.mute);
        }
    });
    let s = shell.clone();
    t.on_alt(move || open(&s, "audio"));
    t
}

fn mic(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Microphone"));
    let Some(audio) = shell.get::<Audio>() else {
        t.unavailable("mic_off", t!("No audio"));
        return t;
    };
    let weak = Rc::downgrade(&t);
    let render = move |state: &AudioState| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        let muted = state.source.as_ref().is_none_or(|s| s.mute);
        t.set(!muted, if muted { "mic_off" } else { "mic" }, if muted { t!("Muted") } else { t!("On") });
        glib::ControlFlow::Continue
    };
    let render = Rc::new(render);
    render(&audio.state());
    let (r_map, a_map) = (render.clone(), audio.clone());
    t.button.connect_map(move |_| {
        r_map(&a_map.state());
    });
    let (r_sub, btn_w) = (render.clone(), t.button.downgrade());
    audio.connect_changed(move |state| {
        let Some(btn) = btn_w.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        r_sub(state)
    });
    t.on_main(move || {
        if let Some(src) = audio.state().source {
            audio.set_source_mute(!src.mute);
        }
    });
    let s = shell.clone();
    t.on_alt(move || open(&s, "audio"));
    t
}

/// Dark Mode: switches a style's day/night twin (kami <-> yoru) natively when one
/// exists, otherwise triggers ii's wallpaper switcher to regenerate Material colours.
fn dark_mode(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Dark mode"));
    let script = glib::user_config_dir().join("quickshell/ii/scripts/colors/switchwall.sh");
    let colors = util::state_dir().with_file_name("quickshell/user/generated/colors.json");
    let weak = Rc::downgrade(&t);
    let (c, s) = (colors.clone(), shell.clone());
    let refresh = t.on_refresh(move || {
        let Some(t) = weak.upgrade() else { return };
        let cur = s.style().current();
        if s.style().meta().pair.is_some() {
            t.button.remove_css_class("unavailable");
            let dark = cur == "yoru";
            t.set(dark, "contrast", if dark { t!("Yoru · dark") } else { t!("Kami · light") });
            return;
        }
        if !script.is_file() {
            t.unavailable("contrast", t!("No switchwall.sh"));
            return;
        }
        t.button.remove_css_class("unavailable");
        let dark = is_dark(&c);
        t.set(dark, "contrast", if dark { t!("Dark") } else { t!("Light") });
    });
    refresh();
    let r = refresh.clone();
    let w = Rc::downgrade(&t);
    shell.style().connect_changed(move |_| {
        let Some(t) = w.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if t.button.is_mapped() {
            r();
        }
        glib::ControlFlow::Continue
    });
    let file = gio::File::for_path(&colors);
    if let Ok(monitor) = file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        let (r, w) = (refresh.clone(), Rc::downgrade(&t));
        monitor.connect_changed(move |_, _, _, _| {
            if w.upgrade().is_some_and(|t| t.button.is_mapped()) {
                r();
            }
        });
        // The monitor lives as long as the tile.
        unsafe { t.button.set_data("sbr-monitor", monitor) };
    }
    let s = shell.clone();
    let script = glib::user_config_dir().join("quickshell/ii/scripts/colors/switchwall.sh");
    t.on_main(move || {
        if let Some(pair) = s.style().meta().pair.clone() {
            let _ = s.style().apply(&pair);
            return;
        }
        if !script.is_file() {
            return;
        }
        let mode = if is_dark(&colors) { "light" } else { "dark" };
        if util::is_test() {
            return log::info!("dark mode: test mode, not switching to {mode}");
        }
        util::spawn_argv(&[&script.to_string_lossy(), "--mode", mode, "--noswitch"]);
    });
    t
}

pub(crate) fn is_dark(colors: &std::path::Path) -> bool {
    let background = std::fs::read_to_string(colors)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["background"].as_str().and_then(|c| gdk::RGBA::parse(c).ok()));
    let Some(c) = background else { return true };
    let (max, min) = (c.red().max(c.green()).max(c.blue()), c.red().min(c.green()).min(c.blue()));
    (max + min) / 2.0 < 0.5
}

fn power_profile(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Power"));
    let Some(power) = shell.get::<Power>() else {
        t.unavailable("settings_slow_motion", t!("Unavailable"));
        return t;
    };
    let weak = Rc::downgrade(&t);
    let p = power.clone();
    let render = move |profile: &str| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !p.has_profiles() {
            t.unavailable("settings_slow_motion", t!("No power service"));
            return glib::ControlFlow::Continue;
        }
        t.button.remove_css_class("unavailable");
        let (icon, name) = match profile {
            "power-saver" => ("energy_savings_leaf", t!("Power saver")),
            "performance" => ("local_fire_department", t!("Performance")),
            _ => ("settings_slow_motion", t!("Balanced")),
        };
        t.set(profile != "balanced", icon, name);
        glib::ControlFlow::Continue
    };
    render(&power.profile());
    let render = Rc::new(render);
    let (r, btn_w) = (render.clone(), t.button.downgrade());
    power.connect_profile(move |p| {
        let Some(btn) = btn_w.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        r(p)
    });
    let (r_map, p_map) = (render.clone(), power.clone());
    t.button.connect_map(move |_| {
        r_map(&p_map.profile());
    });
    let p = power.clone();
    t.on_refresh(move || {
        render(&p.profile());
    });
    t.on_main(move || {
        if let Err(e) = power.cycle_profile() {
            log::warn!("power profile: {e}");
        }
    });
    t
}

fn notifications(shell: &Shell) -> Rc<Tile> {
    let t = Tile::new(t!("Notifications"));
    let render = |t: &Tile, dnd: bool| {
        t.set(!dnd, if dnd { "notifications_paused" } else { "notifications_active" }, if dnd { t!("Quiet") } else { tc!("notifications", "On") });
    };
    render(&t, shell.dnd());
    let weak = Rc::downgrade(&t);
    shell.connect_dnd(move |dnd| match weak.upgrade() {
        Some(t) => {
            render(&t, *dnd);
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    let s = shell.clone();
    t.on_main(move || s.set_dnd(!s.dnd()));
    t
}

fn open(shell: &Shell, panel: &str) {
    if let Err(e) = shell.open_panel(panel) {
        log::warn!("sidebar_right: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::pack;

    #[test]
    fn rows_fill_without_holes() {
        // The laptop's: network, bluetooth, night light, then seven small ones.
        let sizes = [2, 2, 2, 1, 1, 1, 1, 1, 1, 1];
        let placed = pack(&sizes, 5, true);
        assert_eq!(&placed[..4], &[(0, 0, 2), (2, 0, 2), (0, 1, 2), (4, 0, 1)]);
        for row in 0..3 {
            let cells: u8 = placed.iter().filter(|p| p.1 == row).map(|p| p.2).sum();
            assert_eq!(cells, 5, "row {row}: {placed:?}");
        }
        assert_eq!(&placed[7..], &[(0, 2, 2), (2, 2, 2), (4, 2, 1)]);
    }

    #[test]
    fn edit_mode_packs_in_order() {
        assert_eq!(pack(&[2, 2, 2, 1], 5, false), [(0, 0, 2), (2, 0, 2), (0, 1, 2), (2, 1, 1)]);
    }
}

#[cfg(test)]
mod keep_awake_tests {
    /// Takes logind's idle lock for a moment and checks it is listed while the fd
    /// is open and gone once it is closed. Touches the real logind, so on demand:
    /// `cargo test -- --ignored keep_awake`.
    #[test]
    #[ignore]
    fn keep_awake_lock_follows_the_fd() {
        let listed = || {
            let out = std::process::Command::new("systemd-inhibit").args(["--list", "--no-pager"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().any(|l| l.contains("Keep Awake is on"))
        };
        let ctx = gtk::glib::MainContext::default();
        let got = std::rc::Rc::new(std::cell::RefCell::new(None));
        let g = got.clone();
        super::inhibit_idle(move |fd| *g.borrow_mut() = Some(fd));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while got.borrow().is_none() && std::time::Instant::now() < until {
            ctx.iteration(true);
        }
        let fd = got.borrow_mut().take().expect("logind answered").expect("logind gave a lock");
        assert!(listed(), "the lock is listed while held");
        drop(fd);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!listed(), "closing the fd releases it");
    }
}
