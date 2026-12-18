//! The overview's workspace grid, as in ii's OverviewWidget: 5×2 miniatures of the
//! screen at 0.18 scale, the workspace number faint in the middle, every window
//! where it really is with its app icon (and on Hyprland a picture taken once per
//! opening by grim's foreign-toplevel capture). A click focuses a window or switches
//! to the workspace, a middle click closes a window, dragging one onto another
//! workspace moves it there; a border slides to the active workspace.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use gtk::{gdk, gio, glib, graphene, prelude::*, subclass::prelude::*};
use niri_ipc::{Action, WorkspaceReferenceArg};
use serde::Deserialize;

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::hypr::{self, Dispatch};
use crate::niri::{self, Backend};

mod ind_layer_imp {
    use super::*;

    #[derive(Default)]
    pub struct IndLayer {
        pub child: RefCell<Option<gtk::Widget>>,
        pub indicator: RefCell<Option<gtk::Widget>>,
        pub x: Cell<f32>,
        pub y: Cell<f32>,
        pub w: Cell<i32>,
        pub h: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for IndLayer {
        const NAME: &'static str = "YamatoOvIndLayer";
        type Type = super::IndLayer;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for IndLayer {
        fn dispose(&self) {
            if let Some(c) = self.child.take() {
                c.unparent();
            }
            if let Some(i) = self.indicator.take() {
                i.unparent();
            }
        }
    }

    impl WidgetImpl for IndLayer {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match self.child.borrow().as_ref() {
                Some(c) if c.should_layout() => c.measure(orientation, for_size),
                _ => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(c) = self.child.borrow().as_ref()
                && c.should_layout()
            {
                c.allocate(width, height, baseline, None);
            }
            if let Some(ind) = self.indicator.borrow().as_ref()
                && ind.should_layout()
            {
                let (iw, ih) = (self.w.get().max(0), self.h.get().max(0));
                ind.allocate(iw, ih, -1, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            if let Some(c) = self.child.borrow().as_ref() {
                obj.snapshot_child(c, snapshot);
            }
            if let Some(ind) = self.indicator.borrow().as_ref()
                && ind.is_visible()
            {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(self.x.get(), self.y.get()));
                obj.snapshot_child(ind, snapshot);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    /// Holds the workspace grid with a transform-only sliding active-tile ring
    /// (zero relayout, subpixel smooth at 200 Hz).
    pub struct IndLayer(ObjectSubclass<ind_layer_imp::IndLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl IndLayer {
    fn new(child: &impl IsA<gtk::Widget>, indicator: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        child.set_parent(&obj);
        indicator.set_parent(&obj);
        *obj.imp().child.borrow_mut() = Some(child.clone().upcast());
        *obj.imp().indicator.borrow_mut() = Some(indicator.clone().upcast());
        obj
    }

    fn set_pos(&self, x: f32, y: f32) {
        let imp = self.imp();
        if (imp.x.get() - x).abs() > 1e-3 || (imp.y.get() - y).abs() > 1e-3 {
            imp.x.set(x);
            imp.y.set(y);
            self.queue_draw();
        }
    }

    fn set_ind_size(&self, w: i32, h: i32) {
        let imp = self.imp();
        if (imp.w.get(), imp.h.get()) != (w, h) {
            imp.w.set(w);
            imp.h.set(h);
            self.queue_allocate();
        }
    }
}

const COLUMNS: i64 = 5;
const ROWS: i64 = 2;
const SHOWN: i64 = COLUMNS * ROWS;
const SCALE: f64 = 0.18;
/// Spacing between miniatures, as in ii.
const SPACING: i32 = 5;
/// A capture that takes longer (the screen is off) is given up.
const CAPTURE_TIMEOUT: &str = "2";
/// Captures running at once: each is a grim process with its own pipes, and every one
/// makes the compositor copy a window.
const MAX_CAPTURES: usize = 2;

#[derive(Deserialize)]
struct HMonitor {
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
    transform: i32,
    focused: bool,
    #[serde(rename = "activeWorkspace")]
    active: HRef,
    #[serde(default)]
    reserved: [i32; 4],
}

impl HMonitor {
    /// Size in layout coordinates, the ones window positions are given in.
    fn logical(&self) -> (f64, f64) {
        let (w, h) = (self.width as f64 / self.scale, self.height as f64 / self.scale);
        if self.transform % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// The usable area: the screen minus bars' reserved edges.
    fn usable(&self) -> (f64, f64) {
        let (w, h) = self.logical();
        let [l, t, r, b] = self.reserved.map(f64::from);
        ((w - l - r).max(1.0), (h - t - b).max(1.0))
    }
}

/// A special workspace has no id in Hyprland 0.57 (see `hypr::id_or_zero`); as 0 it
/// is none of the numbered ones the grid shows.
#[derive(Deserialize)]
struct HRef {
    #[serde(default, deserialize_with = "hypr::id_or_zero")]
    id: i64,
}

#[derive(Deserialize)]
struct HWorkspace {
    #[serde(default, deserialize_with = "hypr::id_or_zero")]
    id: i64,
    monitor: String,
}

#[derive(Deserialize)]
struct HClient {
    address: String,
    at: [i32; 2],
    size: [i32; 2],
    workspace: HRef,
    class: String,
    title: String,
    mapped: bool,
    floating: bool,
    #[serde(rename = "stableId", default)]
    stable_id: String,
    #[serde(rename = "focusHistoryID", default)]
    focus_history: i64,
}

#[derive(Clone, PartialEq)]
enum Key {
    Hypr(String),
    Niri(u64),
}

impl Key {
    fn encode(&self) -> String {
        match self {
            Key::Hypr(a) => format!("h{a}"),
            Key::Niri(id) => format!("n{id}"),
        }
    }

    fn decode(s: &str) -> Option<Key> {
        match s.split_at_checked(1)? {
            ("h", a) => Some(Key::Hypr(a.into())),
            ("n", id) => id.parse().ok().map(Key::Niri),
            _ => None,
        }
    }
}

struct Win {
    key: Key,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    class: String,
    title: String,
    stable_id: String,
}

struct Tile {
    /// The workspace number shown and switched to.
    number: i64,
    w: f64,
    h: f64,
    windows: Vec<Win>,
    /// On another monitor than the one the overview is on.
    elsewhere: bool,
}

struct Layout {
    tiles: Vec<Tile>,
    /// Index of the active workspace's tile, if it is shown.
    active: Option<usize>,
}

/// A window to take a picture of.
struct Capture {
    address: String,
    stable_id: String,
    factor: f64,
}

pub struct Grid {
    shell: Shell,
    pub root: gtk::Box,
    layer: IndLayer,
    grid: gtk::Grid,
    indicator: gtk::Box,
    ind_x: Anim,
    ind_y: Anim,
    /// Pictures taken during this opening, by window address.
    shots: RefCell<HashMap<String, gdk::Texture>>,
    /// Windows still to be captured, front first; replaced by every build.
    queue: RefCell<VecDeque<Capture>>,
    /// Active captures by window address, cancelled on close and preventing duplicates.
    running: RefCell<HashMap<String, gio::Subprocess>>,
    /// The picture of each window in the current build, which a finished capture fills.
    pictures: RefCell<HashMap<String, gtk::Picture>>,
    /// Workspace numbers of the tiles in the current build, and the active one's tile.
    numbers: RefCell<Vec<i64>>,
    active: Cell<Option<usize>>,
    /// The tile the arrow keys picked; Enter goes there.
    cursor: Cell<Option<usize>>,
    open: Cell<bool>,
    build_gen: Cell<u64>,
    on_done: Box<dyn Fn()>,
    /// A window drag starts (true) or ends (false).
    on_drag: Rc<dyn Fn(bool)>,
}

impl Grid {
    /// `on_done` closes the overview after a switch or focus.
    pub fn new(shell: &Shell, on_done: impl Fn() + 'static, on_drag: impl Fn(bool) + 'static) -> Rc<Self> {
        let grid = gtk::Grid::builder()
            .css_classes(["ov-grid"])
            .row_spacing(SPACING)
            .column_spacing(SPACING)
            .build();
        let indicator = gtk::Box::builder()
            .css_classes(["ov-indicator"])
            .can_target(false)
            .build();
        let layer = IndLayer::new(&grid, &indicator);
        let root = gtk::Box::builder().css_classes(["ov-card"]).halign(gtk::Align::Center).build();
        root.append(&layer);
        let this = Rc::new(Self {
            shell: shell.clone(),
            ind_x: Anim::new(&layer, 0.0, Motion::Quick).with_epsilon(0.05),
            ind_y: Anim::new(&layer, 0.0, Motion::Quick).with_epsilon(0.05),
            root,
            layer,
            grid,
            indicator,
            shots: RefCell::default(),
            queue: RefCell::default(),
            running: RefCell::default(),
            pictures: RefCell::default(),
            numbers: Default::default(),
            active: Cell::new(None),
            cursor: Cell::new(None),
            open: Cell::new(false),
            build_gen: Cell::new(0),
            on_done: Box::new(on_done),
            on_drag: Rc::new(on_drag),
        });
        let l = this.layer.downgrade();
        let ix = this.ind_y.clone();
        this.ind_x.connect_update(move |x| {
            if let Some(l) = l.upgrade() {
                l.set_pos(x as f32, ix.value() as f32);
            }
        });
        let l = this.layer.downgrade();
        let iy = this.ind_x.clone();
        this.ind_y.connect_update(move |y| {
            if let Some(l) = l.upgrade() {
                l.set_pos(iy.value() as f32, y as f32);
            }
        });

        let weak = Rc::downgrade(&this);
        shell.niri().subscribe(move |changed| {
            let Some(grid) = weak.upgrade() else { return glib::ControlFlow::Break };
            if grid.open.get() && (changed.windows || changed.workspaces) {
                grid.rebuild(false);
            }
            glib::ControlFlow::Continue
        });
        this
    }

    pub fn set_open(self: &Rc<Self>, open: bool) {
        if self.open.replace(open) == open { return; }
        self.build_gen.set(self.build_gen.get().wrapping_add(1));
        self.shots.borrow_mut().clear();
        self.queue.borrow_mut().clear();
        self.cursor.set(None);
        if open {
            self.rebuild(true);
        } else {
            for (_, proc) in self.running.borrow_mut().drain() {
                proc.force_exit();
            }
            // Release tile widgets and captured window textures immediately on close.
            while let Some(child) = self.grid.first_child() {
                self.grid.remove(&child);
            }
            self.pictures.borrow_mut().clear();
            self.numbers.borrow_mut().clear();
        }
    }

    /// Moves the keyboard pick by one tile, starting from the active workspace.
    pub fn move_cursor(&self, dx: i64, dy: i64) {
        let len = self.numbers.borrow().len() as i64;
        if len == 0 {
            return;
        }
        let from = self.cursor.get().or(self.active.get()).unwrap_or(0) as i64;
        let col = (from % COLUMNS + dx).clamp(0, COLUMNS - 1);
        let row = (from / COLUMNS + dy).clamp(0, (len - 1) / COLUMNS);
        self.cursor.set(Some((row * COLUMNS + col).min(len - 1) as usize));
        self.mark_cursor();
    }

    /// Goes to the picked workspace and closes the overview; false without a pick.
    pub fn activate_cursor(&self) -> bool {
        let number = self.cursor.get().and_then(|i| self.numbers.borrow().get(i).copied());
        let Some(number) = number else { return false };
        self.switch(number);
        (self.on_done)();
        true
    }

    fn mark_cursor(&self) {
        let cursor = self.cursor.get().map(|i| i as i64);
        for i in 0..self.numbers.borrow().len() as i64 {
            if let Some(tile) = self.grid.child_at((i % COLUMNS) as i32, (i / COLUMNS) as i32) {
                if cursor == Some(i) {
                    tile.add_css_class("selected");
                } else {
                    tile.remove_css_class("selected");
                }
            }
        }
    }

    fn rebuild(self: &Rc<Self>, jump: bool) {
        match self.shell.niri().backend() {
            Backend::Hyprland => {
                let generation = self.build_gen.get().wrapping_add(1);
                self.build_gen.set(generation);
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let layout = gio::spawn_blocking(hypr_layout).await.ok().flatten();
                    let Some(grid) = weak.upgrade() else { return };
                    if grid.open.get() && grid.build_gen.get() == generation {
                        grid.apply_layout(layout, jump);
                    }
                });
            }
            Backend::Niri => {
                let layout = self.niri_layout();
                self.apply_layout(layout, jump);
            }
            Backend::None => self.apply_layout(None, jump),
        }
    }

    fn apply_layout(self: &Rc<Self>, layout: Option<Layout>, jump: bool) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let Some(layout) = layout else {
            self.root.set_visible(false);
            return;
        };
        self.root.set_visible(true);
        let pixel_scale = self.grid.scale_factor().max(1) as f64;
        let mut to_capture = Vec::new();
        for (i, tile) in layout.tiles.iter().enumerate() {
            let (row, col) = (i as i64 / COLUMNS, i as i64 % COLUMNS);
            let widget = self.tile_widget(tile, row, col, pixel_scale, &mut to_capture);
            self.grid.attach(&widget, col as i32, row as i32, 1, 1);
        }
        self.numbers.replace(layout.tiles.iter().map(|t| t.number).collect());
        self.active.set(layout.active);
        self.mark_cursor();
        match layout.active.and_then(|a| layout.tiles.get(a).map(|t| (a, t))) {
            Some((a, t)) => {
                self.indicator.set_visible(true);
                self.layer.set_ind_size(t.w.round() as i32, t.h.round() as i32);
                let (row, col) = (a as i64 / COLUMNS, a as i64 % COLUMNS);
                let x = col as f64 * (t.w.round() + SPACING as f64);
                let y = row as f64 * (t.h.round() + SPACING as f64);
                if jump {
                    self.ind_x.jump(x);
                    self.ind_y.jump(y);
                    self.layer.set_pos(x as f32, y as f32);
                } else {
                    self.ind_x.animate_to(x);
                    self.ind_y.animate_to(y);
                }
            }
            None => self.indicator.set_visible(false),
        }
        let mut queue = self.queue.borrow_mut();
        let mut pictures = self.pictures.borrow_mut();
        queue.clear();
        pictures.clear();
        for (address, stable_id, factor, picture) in to_capture {
            if !self.shots.borrow().contains_key(&address) && !self.running.borrow().contains_key(&address) {
                queue.push_back(Capture { address: address.clone(), stable_id, factor });
            }
            pictures.insert(address, picture);
        }
        drop((queue, pictures));
        self.capture_next();
    }

    fn tile_widget(
        self: &Rc<Self>,
        tile: &Tile,
        row: i64,
        col: i64,
        pixel_scale: f64,
        to_capture: &mut Vec<(String, String, f64, gtk::Picture)>,
    ) -> gtk::Fixed {
        let (tw, th) = (tile.w.round() as i32, tile.h.round() as i32);
        let widget = gtk::Fixed::builder().css_classes(["ov-ws"]).overflow(gtk::Overflow::Hidden).build();
        widget.set_size_request(tw, th);
        // ii rounds the grid's outer corners large and the inner ones very small.
        for (on, class) in [
            (row == 0 && col == 0, "tl"),
            (row == 0 && col == COLUMNS - 1, "tr"),
            (row == ROWS - 1 && col == 0, "bl"),
            (row == ROWS - 1 && col == COLUMNS - 1, "br"),
        ] {
            if on {
                widget.add_css_class(class);
            }
        }
        let voice = if self.shell.style().meta().split {
            crate::features::rail::stations::voice(tile.number as i32)
        } else {
            None
        };
        if tile.windows.is_empty() || voice.is_none() {
            let text = if voice.is_some() { format!("{:02}", tile.number) } else { tile.number.to_string() };
            let number = gtk::Label::builder().label(text).css_classes(["ov-num"]).can_target(false).build();
            number.set_size_request(tw, th);
            widget.put(&number, 0.0, 0.0);
        }
        for win in &tile.windows {
            let (w, h) = (win.w.max(8.0).round() as i32, win.h.max(8.0).round() as i32);
            let (overlay, picture) = self.window_widget(win, w, h);
            if tile.elsewhere {
                overlay.add_css_class("elsewhere");
            }
            widget.put(&overlay, win.x, win.y);
            if let Key::Hypr(address) = &win.key
                && !win.stable_id.is_empty()
            {
                to_capture.push((address.clone(), win.stable_id.clone(), SCALE * pixel_scale, picture));
            }
        }
        if let Some((name, _, full)) = voice {
            let label = gtk::Label::builder().can_target(false)
                .css_classes(["ov-voice", name]).build();
            if tile.windows.is_empty() {
                label.set_label(name);
                label.set_width_request(tw);
                widget.put(&label, 0., f64::from(th) * 0.5 + 21.);
            } else {
                label.set_label(&format!("{:02}   {name}", tile.number));
                label.add_css_class("occupied");
                widget.put(&label, 9., 9.);
            }
            widget.set_tooltip_text(Some(&format!("{:02} · {full}", tile.number)));
        }
        self.wire_tile(&widget, tile.number);
        widget
    }

    fn window_widget(&self, win: &Win, w: i32, h: i32) -> (gtk::Overlay, gtk::Picture) {
        let overlay = gtk::Overlay::builder()
            .css_classes(["ov-win"])
            .tooltip_text(format!("{}\n[{}]", win.title, win.class))
            .overflow(gtk::Overflow::Hidden)
            .build();
        overlay.set_widget_name(&win.key.encode());
        overlay.set_size_request(w, h);
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Fill).can_shrink(true).build();
        if let Key::Hypr(address) = &win.key
            && let Some(texture) = self.shots.borrow().get(address)
        {
            picture.set_paintable(Some(texture));
        }
        overlay.set_child(Some(&picture));
        let badge = self.shell.style().meta().split && w.min(h) >= 70 && !win.stable_id.is_empty();
        let size = if badge { (w.min(h) / 5).clamp(19, 30) } else { (w.min(h) as f64 * 0.35).round().clamp(8., 48.) as i32 };
        let icon = gtk::Image::builder()
            .gicon(&crate::features::ii_bar::app_icon(&win.class))
            .pixel_size(size)
            .halign(gtk::Align::Center)
            .valign(if badge { gtk::Align::End } else { gtk::Align::Center })
            .can_target(false)
            .css_classes(["ov-win-icon"])
            .build();
        if badge { icon.add_css_class("floating"); }
        overlay.add_overlay(&icon);

        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        let key = win.key.encode();
        drag.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&key.to_value())));
        let o = overlay.downgrade();
        let on_drag = self.on_drag.clone();
        drag.connect_drag_begin(move |source, _| {
            on_drag(true);
            if let Some(o) = o.upgrade() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&o))), 0, 0);
            }
        });
        let on_drag = self.on_drag.clone();
        drag.connect_drag_end(move |_, _, _| on_drag(false));
        overlay.add_controller(drag);
        (overlay, picture)
    }

    fn wire_tile(self: &Rc<Self>, tile: &gtk::Fixed, number: i64) {
        let click = gtk::GestureClick::builder().button(0).build();
        let s = Rc::downgrade(self);
        let t = tile.downgrade();
        click.connect_released(move |gesture, _, x, y| {
            let (Some(s), Some(tile)) = (s.upgrade(), t.upgrade()) else { return };
            let window = tile
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_then(|w| std::iter::successors(Some(w), |w| w.parent()).find(|w| w.has_css_class("ov-win")))
                .and_then(|w| Key::decode(&w.widget_name()));
            match (gesture.current_button(), window) {
                (1, Some(key)) => {
                    s.focus(&key);
                    (s.on_done)();
                }
                (1, None) => {
                    s.switch(number);
                    (s.on_done)();
                }
                (2, Some(key)) => s.close_window(&key),
                _ => {}
            }
        });
        tile.add_controller(click);

        let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
        let s = Rc::downgrade(self);
        let t = tile.downgrade();
        drop.connect_enter(move |_, _, _| {
            if let Some(t) = t.upgrade() {
                t.add_css_class("drop");
            }
            gdk::DragAction::MOVE
        });
        let t = tile.downgrade();
        drop.connect_leave(move |_| {
            if let Some(t) = t.upgrade() {
                t.remove_css_class("drop");
            }
        });
        drop.connect_drop(move |target, value, _, _| {
            if let Some(w) = target.widget() {
                w.remove_css_class("drop");
            }
            let (Some(s), Some(key)) = (s.upgrade(), value.get::<String>().ok().and_then(|k| Key::decode(&k))) else {
                return false;
            };
            s.move_window(&key, number);
            true
        });
        tile.add_controller(drop);
    }

    fn focus(&self, key: &Key) {
        match key {
            Key::Hypr(a) => {
                let a = a.clone();
                dispatch_async(move || hypr::dispatch(Dispatch::FocusWindow(&a)));
            }
            Key::Niri(id) => self.shell.niri().action(Action::FocusWindow { id: *id }),
        }
    }

    fn close_window(&self, key: &Key) {
        match key {
            Key::Hypr(a) => {
                let a = a.clone();
                dispatch_async(move || hypr::dispatch(Dispatch::CloseWindow(&a)));
            }
            Key::Niri(id) => self.shell.niri().action(Action::CloseWindow { id: Some(*id) }),
        }
    }

    fn switch(&self, number: i64) {
        match self.shell.niri().backend() {
            Backend::Hyprland => {
                let n = number.to_string();
                dispatch_async(move || hypr::dispatch(Dispatch::Workspace(&n)));
            }
            _ => self.shell.niri().action(Action::FocusWorkspace { reference: index(number) }),
        }
    }

    fn move_window(&self, key: &Key, number: i64) {
        match key {
            Key::Hypr(a) => {
                let (n, a) = (number.to_string(), a.clone());
                dispatch_async(move || hypr::dispatch(Dispatch::MoveSilent(&n, &a)));
            }
            Key::Niri(id) => self.shell.niri().action(Action::MoveWindowToWorkspace {
                window_id: Some(*id),
                reference: index(number),
                focus: false,
            }),
        }
    }

    /// niri: the focused output's workspaces by index, columns laid side by side.
    fn niri_layout(&self) -> Option<Layout> {
        let niri = self.shell.niri();
        let output = niri.focused_output()?;
        let (sw, sh) = self
            .shell
            .focused_monitor()
            .map(|m| {
                let g = m.geometry();
                (g.width() as f64, g.height() as f64)
            })
            .unwrap_or((1920.0, 1080.0));
        let (tw, th) = (sw * SCALE, sh * SCALE);
        let state = niri.state();
        let spaces = niri::workspaces_on(&state, &output);
        let active_idx = spaces.iter().find(|w| w.is_active).map(|w| w.idx as i64).unwrap_or(1);
        let group = (active_idx - 1) / SHOWN;
        let mut tiles = Vec::new();
        let mut active = None;
        for n in group * SHOWN + 1..=(group + 1) * SHOWN {
            let ws = spaces.iter().find(|w| w.idx as i64 == n);
            if ws.is_some_and(|w| w.is_active) {
                active = Some(tiles.len());
            }
            let mut windows: Vec<&niri_ipc::Window> = match ws {
                Some(ws) => state.windows.windows.values().filter(|w| w.workspace_id == Some(ws.id)).collect(),
                None => Vec::new(),
            };
            windows.sort_by_key(|w| (w.is_floating, w.layout.pos_in_scrolling_layout));
            // Column widths and the height taken so far in each, for tiled windows.
            let mut col_w: HashMap<usize, f64> = HashMap::new();
            for w in &windows {
                if let Some((c, _)) = w.layout.pos_in_scrolling_layout {
                    let e = col_w.entry(c).or_default();
                    *e = e.max(w.layout.tile_size.0);
                }
            }
            let mut col_y: HashMap<usize, f64> = HashMap::new();
            let wins = windows
                .iter()
                .map(|w| {
                    let (ww, wh) = w.layout.tile_size;
                    let (x, y) = match (w.layout.pos_in_scrolling_layout, w.layout.tile_pos_in_workspace_view) {
                        (Some((c, _)), _) => {
                            let x: f64 = (1..c).map(|k| col_w.get(&k).copied().unwrap_or(0.0)).sum();
                            let y = col_y.entry(c).or_default();
                            let at = *y;
                            *y += wh;
                            (x, at)
                        }
                        (None, Some(pos)) => pos,
                        (None, None) => (0.0, 0.0),
                    };
                    Win {
                        key: Key::Niri(w.id),
                        x: x * SCALE,
                        y: y * SCALE,
                        w: ww * SCALE,
                        h: wh * SCALE,
                        class: w.app_id.clone().unwrap_or_default(),
                        title: w.title.clone().unwrap_or_default(),
                        stable_id: String::new(),
                    }
                })
                .collect();
            tiles.push(Tile { number: n, w: tw, h: th, windows: wins, elsewhere: false });
        }
        Some(Layout { tiles, active })
    }

    /// Starts queued captures until `MAX_CAPTURES` run; each finished one starts the next.
    fn capture_next(self: &Rc<Self>) {
        while self.open.get() && self.running.borrow().len() < MAX_CAPTURES {
            let Some(Capture { address, stable_id, factor }) = self.queue.borrow_mut().pop_front() else { return };
            let factor = format!("{:.3}", factor.min(1.0));
            // Raw P6 PPM avoids PNG compression in grim and glycin/bwrap decoding in GTK.
            let argv = ["timeout", CAPTURE_TIMEOUT, "grim", "-t", "ppm", "-s", &factor, "-T", &stable_id, "-"];
            let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
            let proc = match gio::Subprocess::newv(
                &argv,
                gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
            ) {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("overview: grim: {e}");
                    continue;
                }
            };
            self.running.borrow_mut().insert(address.clone(), proc.clone());
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let bytes = proc.communicate_future(None).await.ok().and_then(|(bytes, _)| bytes);
                let Some(grid) = weak.upgrade() else { return };
                grid.running.borrow_mut().remove(&address);
                if let Some(texture) = bytes.filter(|_| grid.open.get()).and_then(|b| ppm_to_texture(&b)) {
                    if let Some(picture) = grid.pictures.borrow().get(&address) {
                        picture.set_paintable(Some(&texture));
                    }
                    grid.shots.borrow_mut().insert(address, texture);
                }
                grid.capture_next();
            });
        }
    }
}

/// Parses a binary P6 PPM buffer produced by `grim -t ppm` into a zero-copy
/// RGB888 `gdk::MemoryTexture` without invoking external image loaders.
fn parse_ppm_header(data: &[u8]) -> Option<(i32, i32, usize)> {
    let mut tokens = [0usize; 3];
    let mut found = 0;
    if !data.starts_with(b"P6") || !data.get(2).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    let mut i = 3;
    while found < 3 {
        while i < data.len() {
            if data[i] == b'#' {
                while i < data.len() && data[i] != b'\n' {
                    i += 1;
                }
            } else if data[i].is_ascii_whitespace() {
                i += 1;
            } else {
                break;
            }
        }
        let start = i;
        while i < data.len() && data[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
        let val = std::str::from_utf8(&data[start..i]).ok()?.parse::<usize>().ok()?;
        tokens[found] = val;
        found += 1;
    }
    if !data.get(i).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    let offset = i + 1;
    let (w, h, maxval) = (tokens[0], tokens[1], tokens[2]);
    if w == 0 || h == 0 || maxval != 255 {
        return None;
    }
    let needed = w.checked_mul(h)?.checked_mul(3)?;
    if offset.checked_add(needed)? > data.len() {
        return None;
    }
    Some((i32::try_from(w).ok()?, i32::try_from(h).ok()?, offset))
}

fn ppm_to_texture(bytes: &glib::Bytes) -> Option<gdk::Texture> {
    let (w, h, offset) = parse_ppm_header(bytes.as_ref())?;
    let stride = (w as usize) * 3;
    let pixels = glib::Bytes::from_bytes(bytes, offset..offset + stride * (h as usize));
    Some(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8, &pixels, stride).upcast())
}

fn index(number: i64) -> WorkspaceReferenceArg {
    WorkspaceReferenceArg::Index(number.clamp(1, u8::MAX as i64) as u8)
}

fn dispatch_async(f: impl FnOnce() -> Result<(), String> + Send + 'static) {
    gio::spawn_blocking(move || {
        if let Err(e) = f() {
            log::warn!("overview: hyprland dispatch: {e}");
        }
    });
}

fn parse<T: for<'de> Deserialize<'de>>(what: &str, reply: &str) -> Option<T> {
    serde_json::from_str(reply).map_err(|e| log::warn!("overview: {what}: {e}")).ok()
}

/// Hyprland: workspaces of the active one's group of ten, sized like their monitor.
fn hypr_layout() -> Option<Layout> {
    let parts = hypr::batch(&["j/monitors", "j/workspaces", "j/clients"])
        .map_err(|e| log::warn!("overview: hypr batch: {e}"))
        .ok()?;
    let monitors: Vec<HMonitor> = parse("monitors", &parts[0])?;
    let spaces: Vec<HWorkspace> = parse("workspaces", &parts[1])?;
    let clients: Vec<HClient> = parse("clients", &parts[2])?;
    let home = monitors.iter().find(|m| m.focused).or(monitors.first())?;
    let group = (home.active.id.max(1) - 1) / SHOWN;
    let (hw, hh) = home.usable();
    let mut tiles = Vec::new();
    let mut active = None;
    for n in group * SHOWN + 1..=(group + 1) * SHOWN {
        let mon = spaces
            .iter()
            .find(|w| w.id == n)
            .and_then(|w| monitors.iter().find(|m| m.name == w.monitor))
            .unwrap_or(home);
        if home.active.id == n {
            active = Some(tiles.len());
        }
        // Tiled first, then floating, the most recently focused on top.
        let mut here: Vec<&HClient> = clients.iter().filter(|c| c.mapped && c.workspace.id == n).collect();
        here.sort_by_key(|c| (c.floating, -c.focus_history));
        let (ox, oy) = (mon.x + mon.reserved[0], mon.y + mon.reserved[1]);
        let windows = here
            .into_iter()
            .map(|c| Win {
                key: Key::Hypr(c.address.clone()),
                x: (c.at[0] - ox) as f64 * SCALE,
                y: (c.at[1] - oy) as f64 * SCALE,
                w: c.size[0] as f64 * SCALE,
                h: c.size[1] as f64 * SCALE,
                class: c.class.clone(),
                title: c.title.clone(),
                stable_id: c.stable_id.clone(),
            })
            .collect();
        // Every miniature the size of the focused screen, as ii draws them.
        tiles.push(Tile { number: n, w: hw * SCALE, h: hh * SCALE, windows, elsewhere: mon.name != home.name });
    }
    Some(Layout { tiles, active })
}

#[cfg(test)]
mod tests {
    use super::{HRef, HWorkspace, Key};

    #[test]
    fn special_workspaces_parse() {
        // As Hyprland 0.57 lists a special workspace and a window on it.
        let spaces: Vec<HWorkspace> = serde_json::from_str(
            r#"[{"address":"1","id":1,"type":"normal","name":"1","monitor":"DP-1"},
                {"address":"special:yamato","type":"special","name":"special:yamato","monitor":"DP-1"},
                {"address":"special:x","id":null,"type":"special","name":"special:x","monitor":"DP-1"}]"#,
        )
        .unwrap();
        assert_eq!(spaces.iter().map(|w| w.id).collect::<Vec<_>>(), [1, 0, 0]);
        let on_special: HRef = serde_json::from_str(r#"{"address":"special:yamato","type":"special","name":"special:yamato"}"#).unwrap();
        assert_eq!(on_special.id, 0);
    }

    #[test]
    fn window_keys_round_trip() {
        for k in [Key::Hypr("0x55d1".into()), Key::Niri(42)] {
            assert!(Key::decode(&k.encode()) == Some(k));
        }
        assert!(Key::decode("x1").is_none());
    }

    #[test]
    fn ppm_header_parses_with_comments_and_rejects_truncated() {
        let header = b"P6\n# grim capture\n2 2\n255\n";
        let mut buf = header.to_vec();
        buf.extend_from_slice(&[0u8; 12]);
        assert_eq!(super::parse_ppm_header(&buf), Some((2, 2, header.len())));
        assert_eq!(super::parse_ppm_header(&buf[..buf.len() - 1]), None);
        assert_eq!(super::parse_ppm_header(b"P5\n2 2\n255\n000000000000"), None);
    }
}
