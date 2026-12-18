//! Workspaces as kanji, the active window's title and the keyboard layout, all
//! from niri's event stream.

mod strip;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gdk, glib, pango, prelude::*};
use niri_ipc::state::EventStreamState;
use niri_ipc::{Action, LayoutSwitchTarget, WorkspaceReferenceArg};

use crate::app::Shell;
use crate::niri;
use crate::util;
pub(super) use strip::Strip;

pub fn init(_shell: &Shell) {}

pub fn workspaces(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let strip = Strip::new();
    super::rail::frames::attach(shell, monitor, &strip);
    strip.set_css_classes(&["module", "workspaces"]);
    strip.set_visible(false);
    let Some(output) = monitor.connector() else {
        return strip.upcast();
    };
    let module = Rc::new(Workspaces {
        shell: shell.clone(),
        output: output.into(),
        strip: strip.downgrade(),
        shown: RefCell::default(),
        last_items: RefCell::default(),
    });

    let click = gtk::GestureClick::new();
    let m = module.clone();
    click.connect_pressed(move |_, _, x, _| m.click(x));
    strip.add_controller(click);

    let m = module.clone();
    on_scroll_steps(&strip, move |step| m.scroll(step));

    shell.niri().subscribe(move |changed| {
        let Some(strip) = module.strip.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if changed.workspaces || changed.windows {
            module.update(&strip);
        }
        glib::ControlFlow::Continue
    });
    strip.upcast()
}

pub fn title(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let label = gtk::Label::builder()
        .css_classes(["module", "title"])
        .ellipsize(pango::EllipsizeMode::End)
        .max_width_chars(60)
        .single_line_mode(true)
        .visible(false)
        .build();
    let Some(output) = monitor.connector() else {
        return label.upcast();
    };
    let weak = label.downgrade();
    let s = shell.clone();
    shell.niri().subscribe(move |changed| {
        let Some(label) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if changed.windows || changed.workspaces {
            let title = active_title(&s.niri().state(), &output);
            if let Some(title) = &title && label.label() != *title {
                label.set_label(title);
                label.set_tooltip_text(Some(title));
            }
            label.set_visible(title.is_some());
        }
        glib::ControlFlow::Continue
    });
    label.upcast()
}

pub fn keyboard(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let label = gtk::Label::builder().css_classes(["module", "keyboard"]).visible(false).build();
    let click = gtk::GestureClick::new();
    let s = shell.clone();
    click.connect_pressed(move |_, _, _, _| {
        s.niri().action(Action::SwitchLayout { layout: LayoutSwitchTarget::Next });
    });
    label.add_controller(click);

    let weak = label.downgrade();
    let s = shell.clone();
    shell.niri().subscribe(move |changed| {
        let Some(label) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if changed.keyboard {
            let layout = switchable_layout(&s.niri().state());
            if let Some(name) = &layout {
                let code = layout_code(name);
                if label.label() != code {
                    label.set_label(&code);
                }
                if label.tooltip_text().as_deref() != Some(name.as_str()) {
                    label.set_tooltip_text(Some(name));
                }
            }
            label.set_visible(layout.is_some());
        }
        glib::ControlFlow::Continue
    });
    label.upcast()
}

/// Calls `step` with the whole wheel notches scrolled (down is positive). Smooth
/// deltas add up to a notch first, so a swipe moves one step per notch of distance,
/// not one per event.
pub(super) fn on_scroll_steps(widget: &impl IsA<gtk::Widget>, step: impl Fn(i32) + 'static) {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let carry = Cell::new(0.0);
    scroll.connect_scroll(move |_, _, dy| {
        let (whole, rest) = notches(carry.get(), dy);
        carry.set(rest);
        if whole != 0 {
            step(whole);
        }
        glib::Propagation::Stop
    });
    widget.add_controller(scroll);
}

/// Adds `dy` to the carried fraction of a notch: whole notches and the new carry.
pub(super) fn notches(carry: f64, dy: f64) -> (i32, f64) {
    let sum = carry + dy;
    let whole = sum.trunc();
    (whole as i32, sum - whole)
}

struct Workspaces {
    shell: Shell,
    output: String,
    strip: glib::WeakRef<Strip>,
    /// The strip's items: workspace ids in order, with their labels.
    shown: RefCell<Vec<(u64, gtk::Label)>>,
    last_items: RefCell<Vec<Item>>,
}

impl Workspaces {
    fn update(&self, strip: &Strip) {
        let niri = self.shell.niri();
        let items = items(&niri.state(), &self.output, niri.backend() == niri::Backend::Hyprland);
        if *self.last_items.borrow() == items {
            return;
        }
        let same = self.shown.borrow().iter().map(|(id, _)| *id).eq(items.iter().map(|i| i.id));
        if !same {
            log::debug!("workspaces on {}: {} items, rebuilt", self.output, items.len());
            let shown: Vec<(u64, gtk::Label)> = items
                .iter()
                .map(|i| (i.id, gtk::Label::builder().css_classes(["ws-item"]).build()))
                .collect();
            let labels: Vec<gtk::Label> = shown.iter().map(|(_, l)| l.clone()).collect();
            strip.set_items(&labels);
            *self.shown.borrow_mut() = shown;
        }
        let shown = self.shown.borrow();
        for (item, (_, label)) in items.iter().zip(shown.iter()) {
            if label.label() != item.label { label.set_label(&item.label); }
            set_class(label, "active", item.active);
            set_class(label, "focused", item.focused);
            set_class(label, "urgent", item.urgent);
            set_class(label, "empty", item.empty);
        }
        strip.set_active(items.iter().position(|i| i.active));
        set_class(strip, "focused", items.iter().any(|i| i.focused));
        strip.set_visible(!items.is_empty());
        *self.last_items.borrow_mut() = items;
    }

    fn click(&self, x: f64) {
        let Some(strip) = self.strip.upgrade() else {
            return;
        };
        let id = strip.item_at(x).and_then(|i| self.shown.borrow().get(i).map(|(id, _)| *id));
        if let Some(id) = id {
            self.focus(id);
        }
    }

    fn scroll(&self, step: i32) {
        let id = neighbour(&self.shell.niri().state(), &self.output, step);
        if let Some(id) = id {
            self.focus(id);
        }
    }

    fn focus(&self, id: u64) {
        let reference = WorkspaceReferenceArg::Id(id);
        self.shell.niri().action(Action::FocusWorkspace { reference });
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[derive(Debug, PartialEq)]
struct Item {
    id: u64,
    label: String,
    active: bool,
    focused: bool,
    urgent: bool,
    empty: bool,
}

/// What the strip shows for `output`. niri always keeps an empty workspace at the
/// end; it is left out unless the user is on it (or `keep_last`, for Hyprland's
/// fixed 1–10).
fn items(state: &EventStreamState, output: &str, keep_last: bool) -> Vec<Item> {
    let on = |id: u64| {
        let windows = state.windows.windows.values();
        windows.filter(move |w| w.workspace_id == Some(id))
    };
    let mut list = niri::workspaces_on(state, output);
    if let Some(last) = list.last()
        && !keep_last
        && last.name.is_none()
        && !last.is_active
        && on(last.id).next().is_none()
    {
        list.pop();
    }
    list.into_iter()
        .map(|ws| Item {
            id: ws.id,
            label: ws.name.clone().unwrap_or_else(|| util::kanji_number(ws.idx.into())),
            active: ws.is_active,
            focused: ws.is_focused,
            urgent: ws.is_urgent || on(ws.id).any(|w| w.is_urgent),
            empty: on(ws.id).next().is_none(),
        })
        .collect()
}

/// The workspace `step` places from the active one on `output`, stopping at the
/// ends; `None` when that is the active one.
fn neighbour(state: &EventStreamState, output: &str, step: i32) -> Option<u64> {
    let list = niri::workspaces_on(state, output);
    let active = list.iter().position(|w| w.is_active)?;
    let last = list.len() - 1;
    let next = active.saturating_add_signed(step as isize).min(last);
    (next != active).then(|| list[next].id)
}

fn active_title(state: &EventStreamState, output: &str) -> Option<String> {
    let window = niri::active_window_on(state, output)?;
    [&window.title, &window.app_id]
        .into_iter()
        .flatten()
        .map(|t| t.trim())
        .find(|t| !t.is_empty())
        .map(String::from)
}

/// The current layout's name, when there is another one to switch to.
pub(super) fn switchable_layout(state: &EventStreamState) -> Option<String> {
    let layouts = state.keyboard_layouts.keyboard_layouts.as_ref()?;
    if layouts.names.len() < 2 {
        return None;
    }
    layouts.names.get(usize::from(layouts.current_idx)).cloned()
}

pub(super) fn layout_code(name: &str) -> String {
    if name.starts_with("English") {
        return "EN".into();
    }
    if name.starts_with("Russian") {
        return "RU".into();
    }
    name.chars().filter(|c| c.is_alphabetic()).take(2).flat_map(char::to_uppercase).collect()
}

#[cfg(test)]
mod tests {
    use niri_ipc::{KeyboardLayouts, Window, WindowLayout, Workspace};

    use super::*;

    fn workspace(id: u64, idx: u8, output: &str) -> Workspace {
        Workspace {
            id,
            idx,
            name: None,
            output: Some(output.into()),
            is_urgent: false,
            is_active: false,
            is_focused: false,
            active_window_id: None,
        }
    }

    fn window(id: u64, workspace_id: u64) -> Window {
        Window {
            id,
            title: Some(format!("window {id}")),
            app_id: Some("kitty".into()),
            pid: None,
            workspace_id: Some(workspace_id),
            is_focused: false,
            is_floating: false,
            is_urgent: false,
            layout: WindowLayout {
                pos_in_scrolling_layout: None,
                tile_size: (0.0, 0.0),
                window_size: (0, 0),
                tile_pos_in_workspace_view: None,
                window_offset_in_tile: (0.0, 0.0),
            },
            focus_timestamp: None,
        }
    }

    /// Workspaces 1..=3 on "A" (1 active and focused, 2 with a window, 3 the empty
    /// trailing one) and workspace 4 on "B".
    fn state() -> EventStreamState {
        let mut state = EventStreamState::default();
        let mut list = vec![workspace(1, 1, "A"), workspace(2, 2, "A"), workspace(3, 3, "A")];
        list[0].is_active = true;
        list[0].is_focused = true;
        list[0].active_window_id = Some(10);
        list.push(workspace(4, 1, "B"));
        state.workspaces.workspaces = list.into_iter().map(|w| (w.id, w)).collect();
        state.windows.windows =
            [window(10, 1), window(20, 2), window(40, 4)].into_iter().map(|w| (w.id, w)).collect();
        state
    }

    #[test]
    fn hides_the_trailing_empty_workspace() {
        let items = items(&state(), "A", false);
        let ids: Vec<u64> = items.iter().map(|i| i.id).collect();
        assert_eq!(ids, [1, 2]);
        assert_eq!(items[0].label, "一");
        assert!(items[0].active && items[0].focused && !items[0].empty);
        assert!(!items[1].active && !items[1].empty);
    }

    #[test]
    fn shows_the_trailing_workspace_when_active() {
        let mut state = state();
        for ws in
            state.workspaces.workspaces.values_mut().filter(|w| w.output.as_deref() == Some("A"))
        {
            ws.is_active = ws.id == 3;
        }
        let items = items(&state, "A", false);
        assert_eq!(items.len(), 3);
        assert!(items[2].active && items[2].empty);
        assert_eq!(items[2].label, "三");
    }

    #[test]
    fn named_and_urgent() {
        let mut state = state();
        state.workspaces.workspaces.get_mut(&2).unwrap().name = Some("web".into());
        state.windows.windows.get_mut(&20).unwrap().is_urgent = true;
        let items = items(&state, "A", false);
        assert_eq!(items[1].label, "web");
        assert!(items[1].urgent && !items[0].urgent);
    }

    #[test]
    fn neighbours_stop_at_the_ends() {
        let state = state();
        assert_eq!(neighbour(&state, "A", 1), Some(2));
        // The hidden trailing workspace is reachable, as with niri's own binds.
        assert_eq!(neighbour(&state, "A", 2), Some(3));
        assert_eq!(neighbour(&state, "A", 9), Some(3));
        assert_eq!(neighbour(&state, "A", -1), None);
        assert_eq!(neighbour(&state, "B", 1), None);
        assert_eq!(neighbour(&state, "C", 1), None);
    }

    #[test]
    fn title_of_the_active_window() {
        let mut state = state();
        assert_eq!(active_title(&state, "A").as_deref(), Some("window 10"));
        state.windows.windows.get_mut(&10).unwrap().title = Some(" ".into());
        assert_eq!(active_title(&state, "A").as_deref(), Some("kitty"));
        assert_eq!(active_title(&state, "B"), None);
    }

    #[test]
    fn smooth_scrolling_adds_up_to_notches() {
        let close = |(n, carry): (i32, f64), (m, expected): (i32, f64)| {
            n == m && (carry - expected).abs() < 1e-9
        };
        assert!(close(notches(0.0, 1.0), (1, 0.0)));
        assert!(close(notches(0.0, -3.0), (-3, 0.0)));
        assert!(close(notches(0.0, 0.4), (0, 0.4)));
        assert!(close(notches(0.4, 0.7), (1, 0.1)));
        assert!(close(notches(0.3, -0.5), (0, -0.2)));
        assert!(close(notches(-0.6, -0.6), (-1, -0.2)));
    }

    #[test]
    fn layout_codes() {
        assert_eq!(layout_code("English (US)"), "EN");
        assert_eq!(layout_code("Russian"), "RU");
        assert_eq!(layout_code("German"), "GE");
        assert_eq!(layout_code("ελληνικά"), "ΕΛ");
    }

    #[test]
    fn single_layout_is_not_switchable() {
        let mut state = EventStreamState::default();
        let layouts = |names: &[&str], current_idx| KeyboardLayouts {
            names: names.iter().map(|n| n.to_string()).collect(),
            current_idx,
        };
        state.keyboard_layouts.keyboard_layouts = Some(layouts(&["English (US)"], 0));
        assert_eq!(switchable_layout(&state), None);
        state.keyboard_layouts.keyboard_layouts = Some(layouts(&["English (US)", "Russian"], 1));
        assert_eq!(switchable_layout(&state).as_deref(), Some("Russian"));
    }
}
