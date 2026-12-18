//! ii's Workspaces.qml: ten 26 px cells per group, occupied ones joined into pills,
//! a primary pill that stretches between the old and the new workspace, and the
//! kanji number or the app icon of the workspace's window. Holding Super shows the
//! numbers with the icons shrunk into the corner (`SuperNumbers`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, gio, glib, prelude::*};
use niri_ipc::{Action, WorkspaceReferenceArg};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::util::Subscribers;
use crate::niri::Backend;
use crate::{global_shortcuts, niri, util};

const SHOWN: usize = 10;
const CELL: f64 = 26.0;
const INDICATOR: f64 = 22.0;
const ICON: i32 = 18;
/// workspaceIconSizeShrinked, and how far it hangs past the cell (workspaceIconMarginShrinked).
const ICON_SMALL: i32 = 14;
const ICON_SMALL_OUT: i32 = 4;
/// bar.autoHide.showWhenPressingSuper.delay in the user's ii config.
const NUMBERS_DELAY: Duration = Duration::from_millis(140);

/// ii's workspaceNumber: Super held for NUMBERS_DELAY shows the numbers; a key or a
/// click meanwhile (the overview's Interrupt) cancels the wait, as ii stops its timer.
#[derive(Default)]
pub struct SuperNumbers {
    shown: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    changed: Subscribers<bool>,
}

impl SuperNumbers {
    pub fn interrupt(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    fn set(&self, shown: bool) {
        if self.shown.replace(shown) != shown {
            self.changed.emit(&shown);
        }
    }
}

pub fn init(shell: &Shell) {
    let numbers = Rc::new(SuperNumbers::default());
    shell.provide(numbers.clone());
    global_shortcuts::register("workspaceNumber", "Hold to show workspace numbers, release to show icons", move |pressed| {
        numbers.interrupt();
        if !pressed {
            numbers.set(false);
            return;
        }
        let weak = Rc::downgrade(&numbers);
        let timer = glib::timeout_add_local_once(NUMBERS_DELAY, move || {
            if let Some(numbers) = weak.upgrade() {
                numbers.timer.take();
                numbers.set(true);
            }
        });
        numbers.timer.replace(Some(timer));
    });
}

#[derive(Clone, Default, PartialEq, Eq)]
struct CellState {
    n: u64,
    occ: bool,
    join_l: bool,
    join_r: bool,
    active: bool,
    app: Option<String>,
    held: bool,
}

struct Cellw {
    bg: gtk::Box,
    stack: gtk::Stack,
    number: gtk::Label,
    image: gtk::Image,
    small: gtk::Image,
    last: RefCell<Option<CellState>>,
}

struct Module {
    shell: Shell,
    output: String,
    cells: Vec<Cellw>,
    /// First workspace number of the shown group (0, 10, 20…).
    group: Cell<u64>,
    active: Cell<u64>,
    numbers: Option<Rc<SuperNumbers>>,
    lead: Anim,
    trail: Anim,
}

pub fn workspaces(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let backgrounds = gtk::Box::builder().css_classes(["ii-ws-bgs"]).valign(gtk::Align::Center).build();
    let numbers = gtk::Box::builder().css_classes(["ii-ws-cells"]).build();
    let indicator = gtk::Box::builder().css_classes(["ii-ws-active"]).build();
    let overlay = gtk::Overlay::builder().css_classes(["ii-workspaces"]).child(&backgrounds).build();
    overlay.add_overlay(&indicator);
    overlay.add_overlay(&numbers);
    overlay.set_measure_overlay(&numbers, true);

    let mut cells = Vec::new();
    for _ in 0..SHOWN {
        let bg = gtk::Box::builder().css_classes(["ii-ws-bg"]).width_request(CELL as i32).height_request(CELL as i32).build();
        backgrounds.append(&bg);
        let number = gtk::Label::builder().css_classes(["ii-ws-number"]).build();
        let image = gtk::Image::builder().pixel_size(ICON).css_classes(["ii-ws-icon"]).build();
        let stack = gtk::Stack::builder()
            .css_classes(["ii-ws-cell"])
            .width_request(CELL as i32)
            .height_request(CELL as i32)
            .valign(gtk::Align::Center)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        stack.add_named(&number, Some("number"));
        stack.add_named(&image, Some("icon"));
        let small = gtk::Image::builder().pixel_size(ICON_SMALL).css_classes(["ii-ws-icon", "ii-ws-small"]).build();
        let cell = gtk::Overlay::builder().child(&stack).build();
        cell.add_overlay(&small);
        cell.connect_get_child_position(|_, _| {
            let at = CELL as i32 - ICON_SMALL + ICON_SMALL_OUT;
            Some(gdk::Rectangle::new(at, at, ICON_SMALL, ICON_SMALL))
        });
        numbers.append(&cell);
        cells.push(Cellw { bg, stack, number, image, small, last: RefCell::new(None) });
    }

    let Some(output) = monitor.connector() else {
        return overlay.upcast();
    };
    let module = Rc::new(Module {
        shell: shell.clone(),
        output: output.into(),
        cells,
        group: Cell::new(0),
        active: Cell::new(1),
        numbers: shell.get::<SuperNumbers>(),
        lead: Anim::new(&overlay, 0.0, Motion::Quick).with_epsilon(0.001),
        trail: Anim::new(&overlay, 0.0, Motion::Panel).with_epsilon(0.001),
    });
    let last_span = Rc::new(Cell::new((i32::MIN, i32::MIN)));
    for anim in [&module.lead, &module.trail] {
        let (weak, m, last_span) = (overlay.downgrade(), Rc::downgrade(&module), last_span.clone());
        anim.connect_update(move |_| {
            let (Some(o), Some(m)) = (weak.upgrade(), m.upgrade()) else { return };
            let (a, b) = (m.lead.value(), m.trail.value());
            let span = (
                (a.min(b) * CELL + 2.0).round() as i32,
                ((a - b).abs() * CELL + INDICATOR).round() as i32,
            );
            if last_span.replace(span) != span {
                o.queue_allocate();
            }
        });
    }
    let m = Rc::downgrade(&module);
    overlay.connect_get_child_position(move |overlay, child| {
        let m = m.upgrade()?;
        if !child.has_css_class("ii-ws-active") {
            return None;
        }
        let (a, b) = (m.lead.value(), m.trail.value());
        let y = ((overlay.height() as f64 - INDICATOR) / 2.0).round();
        let rect = gdk::Rectangle::new(
            (a.min(b) * CELL + 2.0).round() as i32,
            y as i32,
            ((a - b).abs() * CELL + INDICATOR).round() as i32,
            INDICATOR as i32,
        );
        Some(rect)
    });

    let click = gtk::GestureClick::builder().button(0).build();
    let m = module.clone();
    click.connect_pressed(move |g, _, x, _| match g.current_button() {
        gdk::BUTTON_PRIMARY => {
            let i = (x / CELL).floor().clamp(0.0, SHOWN as f64 - 1.0) as u64;
            m.focus(m.group.get() + i + 1);
        }
        gdk::BUTTON_SECONDARY => {
            let _ = m.shell.toggle_panel("overview");
        }
        _ => {}
    });
    overlay.add_controller(click);

    let m = module.clone();
    super::super::workspaces::on_scroll_steps(&overlay, move |step| {
        let to = (m.active.get() as i64 + i64::from(step.signum())).max(1);
        m.focus(to as u64);
    });

    if let Some(numbers) = &module.numbers {
        let (weak, m) = (overlay.downgrade(), Rc::downgrade(&module));
        numbers.changed.add(move |_| {
            let (Some(_), Some(m)) = (weak.upgrade(), m.upgrade()) else { return glib::ControlFlow::Break };
            m.update(false);
            glib::ControlFlow::Continue
        });
    }

    let weak = overlay.downgrade();
    module.update(true);
    shell.niri().subscribe(move |changed| {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        if changed.workspaces || changed.windows {
            module.update(false);
        }
        glib::ControlFlow::Continue
    });
    overlay.upcast()
}

impl Module {
    fn focus(&self, n: u64) {
        self.shell.niri().action(Action::FocusWorkspace { reference: WorkspaceReferenceArg::Index(n.min(255) as u8) });
    }

    fn update(&self, first: bool) {
        let state = self.shell.niri().state();
        // niri numbers workspaces per output; Hyprland's are shared, so every bar shows
        // them all and marks the one active on its own monitor.
        let list: Vec<_> = match self.shell.niri().backend() {
            Backend::Hyprland => state.workspaces.workspaces.values().collect(),
            _ => niri::workspaces_on(&state, &self.output),
        };
        let active = list
            .iter()
            .find(|w| w.is_active && w.output.as_deref() == Some(self.output.as_str()))
            .map_or(1, |w| w.idx as u64)
            .max(1);
        let group = (active - 1) / SHOWN as u64 * SHOWN as u64;
        self.group.set(group);
        self.active.set(active);

        // Workspace number → app id of its window (the active one when known).
        let mut apps: HashMap<u64, Option<String>> = HashMap::new();
        for ws in &list {
            let mut windows = state.windows.windows.values().filter(|w| w.workspace_id == Some(ws.id));
            let first_window = windows.next();
            if first_window.is_none() {
                continue;
            }
            let app = ws
                .active_window_id
                .and_then(|id| state.windows.windows.get(&id))
                .or(first_window)
                .and_then(|w| w.app_id.clone());
            apps.insert(ws.idx as u64, app);
        }
        drop(state);

        let held = self.numbers.as_ref().is_some_and(|n| n.shown.get());
        let occupied: Vec<bool> = (0..SHOWN).map(|i| apps.contains_key(&(group + i as u64 + 1))).collect();
        for (i, cell) in self.cells.iter().enumerate() {
            let n = group + i as u64 + 1;
            let occ = occupied[i];
            let join_l = occ && i > 0 && occupied[i - 1];
            let join_r = occ && i + 1 < SHOWN && occupied[i + 1];
            let is_active = n == active;
            let app = apps.get(&n).and_then(|a| a.as_deref());
            let next = CellState {
                n,
                occ,
                join_l,
                join_r,
                active: is_active,
                app: app.map(str::to_owned),
                held,
            };
            let prev = cell.last.borrow();
            if prev.as_ref() == Some(&next) {
                continue;
            }
            let num_changed = prev.as_ref().is_none_or(|p| p.n != n);
            let app_changed = prev.as_ref().is_none_or(|p| p.app != next.app);
            drop(prev);

            set_class(&cell.bg, "occupied", occ);
            set_class(&cell.bg, "join-left", join_l);
            set_class(&cell.bg, "join-right", join_r);
            set_class(&cell.stack, "occupied", occ);
            set_class(&cell.stack, "active", is_active);
            if num_changed {
                cell.number.set_label(&util::kanji_number(n as u32));
            }
            if app_changed
                && let Some(app) = app
            {
                let icon = app_icon(app);
                cell.image.set_from_gicon(&icon);
                cell.small.set_from_gicon(&icon);
            }
            let child_name = if app.is_some() && !held { "icon" } else { "number" };
            if cell.stack.visible_child_name().as_deref() != Some(child_name) {
                cell.stack.set_visible_child_name(child_name);
            }
            set_class(&cell.small, "shown", app.is_some() && held);
            *cell.last.borrow_mut() = Some(next);
        }

        let target = (active - group - 1) as f64;
        if first {
            self.lead.jump(target);
            self.trail.jump(target);
        } else {
            self.lead.animate_to(target);
            self.trail.animate_to(target);
        }
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on { widget.add_css_class(class) } else { widget.remove_css_class(class) }
}

thread_local! {
    static APPS: HashMap<String, gio::Icon> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|a| {
            let id = a.id()?;
            Some((id.strip_suffix(".desktop").unwrap_or(&id).to_lowercase(), a.icon()?))
        })
        .collect();
    static ICON_CACHE: RefCell<HashMap<String, gio::Icon>> = RefCell::new(HashMap::new());
}

/// Resolve the full Wayland app ID first. For sandboxed apps the desktop
/// entry and the window class can differ by a reverse-domain prefix.
pub(crate) fn app_icon(class: &str) -> gio::Icon {
    if let Some(icon) = ICON_CACHE.with(|c| c.borrow().get(class).cloned()) {
        return icon;
    }
    let lower = class.to_lowercase();
    let leaf = lower.rsplit('.').next().unwrap_or(&lower);
    let found = APPS.with(|apps| {
        apps.get(&lower)
            .or_else(|| apps.get(leaf))
            .or_else(|| apps.get(&format!("{lower}-launcher")))
            .or_else(|| apps.iter().find(|(id, _)| id.rsplit('.').next() == Some(lower.as_str())).map(|(_, i)| i))
            .cloned()
    });
    let icon = found.unwrap_or_else(|| gio::ThemedIcon::from_names(&[lower.as_str(), leaf, "application-x-executable"]).upcast());
    ICON_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(class.to_owned(), icon.clone());
    });
    icon
}
