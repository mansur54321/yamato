//! The notification centre: quick toggles over the history, newest first. Opening
//! it marks everything read. Up/Down move through the entries, Delete dismisses
//! one, Enter runs its default action.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use chrono::Local;
use gtk::{gdk, glib, prelude::*};

use super::MinuteTicker;
use super::card::{Card, Kind};
use super::service::{Event, Notification, Notifications};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;

pub const NAME: &str = "notifications";
/// Command, glyph and label of each quick toggle; a tile hides while its command is missing.
const TOGGLES: [(&str, &str, &str); 3] = [
    ("dnd", "静", "Do not disturb"),
    ("dt", "魔", "Devil Trigger"),
    ("bar", "帯", "Bar"),
];
/// The list scrolls past this height.
const MAX_LIST_HEIGHT: i32 = 560;

struct Center {
    shell: Shell,
    service: Rc<Notifications>,
    list: gtk::ListBox,
    scroller: gtk::ScrolledWindow,
    empty: gtk::Box,
    clear: gtk::Button,
    toggles: Vec<(&'static str, gtk::Button)>,
    rows: RefCell<HashMap<u32, (gtk::ListBoxRow, Card)>>,
    ticker: MinuteTicker,
}

pub fn register(shell: &Shell, service: &Rc<Notifications>) {
    let service = service.clone();
    shell.register_panel(NAME, move |shell| build(shell, &service));
}

fn build(shell: &Shell, service: &Rc<Notifications>) -> Panel {
    let tiles = gtk::Box::builder().css_classes(["notif-toggles"]).homogeneous(true).build();
    let toggles = TOGGLES
        .iter()
        .map(|&(cmd, glyph, text)| {
            let column = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .css_classes(["notif-toggle-box"])
                .build();
            column.append(&gtk::Label::builder().label(glyph).css_classes(["notif-toggle-glyph", "display"]).build());
            column.append(&gtk::Label::builder().label(text).css_classes(["notif-toggle-text"]).build());
            let class = format!("notif-toggle-{cmd}");
            let button = gtk::Button::builder()
                .child(&column)
                .css_classes(["toggle", "notif-toggle", class.as_str()])
                .build();
            tiles.append(&button);
            (cmd, button)
        })
        .collect();

    let title = gtk::Label::builder()
        .label("通知 · NOTIFICATIONS")
        .css_classes(["section-title"])
        .xalign(0.0)
        .hexpand(true)
        .build();
    let clear = gtk::Button::builder().label("Clear").css_classes(["chip", "notif-clear"]).build();
    let head = gtk::Box::builder().css_classes(["notif-center-head"]).build();
    head.append(&title);
    head.append(&clear);

    let list = gtk::ListBox::builder()
        .css_classes(["notif-list"])
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .css_classes(["notif-scroll"])
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(MAX_LIST_HEIGHT)
        .child(&list)
        .build();

    let empty = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["notif-empty"])
        .build();
    empty.append(&gtk::Label::builder().label("静").css_classes(["notif-empty-glyph", "display", "dim"]).build());
    empty.append(&gtk::Label::builder().label("No notifications").css_classes(["dim"]).build());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["notif-center"])
        .build();
    for widget in [tiles.upcast_ref::<gtk::Widget>(), head.upcast_ref(), scroller.upcast_ref(), empty.upcast_ref()] {
        content.append(widget);
    }

    let center = Rc::new(Center {
        shell: shell.clone(),
        service: service.clone(),
        list,
        scroller,
        empty,
        clear,
        toggles,
        rows: RefCell::default(),
        ticker: MinuteTicker::default(),
    });
    for n in service.history() {
        center.add(&n, -1);
    }
    center.update_empty();
    center.connect();

    let panel = Panel::new(shell, NAME, Placement::TopRight, Reveal::Down, &content);
    let opened = center.clone();
    panel.connect_opened(move || opened.opened());
    panel.connect_closed(move || center.closed());
    panel
}

/// Runs an action of an entry; whatever it brings up should not sit under the panel.
fn act(shell: &Shell, service: &Notifications, id: u32, key: &str) {
    service.invoke(id, key);
    if let Err(e) = shell.close_panel(NAME) {
        log::warn!("{e}");
    }
}

impl Center {
    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.service.subscribe(move |event| match weak.upgrade() {
            Some(center) => {
                center.on_event(event);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });

        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(center) = weak.upgrade() {
                center.activated(row);
            }
        });
        // `.row.selected` is the shared look of the keyboard cursor.
        self.list.connect_row_selected(|list, _| {
            let mut index = 0;
            while let Some(row) = list.row_at_index(index) {
                if row.is_selected() {
                    row.add_css_class("selected");
                } else {
                    row.remove_css_class("selected");
                }
                index += 1;
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(center) if key == gdk::Key::Delete || key == gdk::Key::KP_Delete => center.delete_focused(),
            _ => glib::Propagation::Proceed,
        });
        self.list.add_controller(keys);

        let weak = Rc::downgrade(self);
        self.clear.connect_clicked(move |_| {
            if let Some(center) = weak.upgrade() {
                center.service.clear();
                center.focus_first();
            }
        });

        for (cmd, button) in &self.toggles {
            let (weak, cmd) = (Rc::downgrade(self), *cmd);
            button.connect_clicked(move |_| {
                if let Some(center) = weak.upgrade() {
                    if let Err(e) = center.shell.run_command(&[cmd.into(), "toggle".into()]) {
                        log::warn!("{cmd} toggle: {e}");
                    }
                    center.refresh_toggles();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.shell.connect_dnd(move |_| {
            let Some(center) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // Devil Trigger turns DND on before it records its own state.
            glib::idle_add_local_once(move || center.refresh_toggles());
            glib::ControlFlow::Continue
        });
    }

    fn on_event(&self, event: &Event) {
        match event {
            Event::Added(n) if !n.transient => self.add(n, 0),
            Event::Replaced(n) => {
                self.remove(n.id);
                if !n.transient {
                    self.add(n, 0);
                }
            }
            Event::Removed(id) => self.remove(*id),
            Event::Icon(n) => {
                let card = self.rows.borrow().get(&n.id).map(|(_, card)| card.clone());
                if let Some(card) = card {
                    card.set_icon(n);
                }
                return;
            }
            Event::Added(_) | Event::Read | Event::Panel(_) => return,
        }
        self.update_empty();
    }

    fn add(&self, n: &Rc<Notification>, position: i32) {
        let id = n.id;
        let (shell, service) = (self.shell.clone(), self.service.clone());
        let card = Card::new(&self.service, n, Kind::Row, move |key| act(&shell, &service, id, key));
        let row = gtk::ListBoxRow::builder()
            .css_classes(["row", "notif-row"])
            .child(card.root())
            .build();
        if n.critical() {
            row.add_css_class("critical");
        }
        let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
        let service = self.service.clone();
        middle.connect_released(move |_, _, _, _| service.dismiss(id));
        row.add_controller(middle);
        self.list.insert(&row, position);
        self.rows.borrow_mut().insert(id, (row, card));
    }

    fn remove(&self, id: u32) {
        let removed = self.rows.borrow_mut().remove(&id);
        if let Some((row, _)) = removed {
            self.list.remove(&row);
        }
    }

    fn row_id(&self, row: &gtk::ListBoxRow) -> Option<u32> {
        self.rows.borrow().iter().find(|(_, (r, _))| r == row).map(|(id, _)| *id)
    }

    fn update_empty(&self) {
        let any = !self.rows.borrow().is_empty();
        self.scroller.set_visible(any);
        self.clear.set_visible(any);
        self.empty.set_visible(!any);
    }

    fn activated(&self, row: &gtk::ListBoxRow) {
        if let Some(id) = self.row_id(row)
            && self.service.get(id).is_some_and(|n| n.has_default())
        {
            act(&self.shell, &self.service, id, "default");
        }
    }

    /// Dismisses the entry under the keyboard cursor and moves to its neighbour.
    fn delete_focused(&self) -> glib::Propagation {
        let Some(row) = self.list.focus_child().and_then(|w| w.downcast::<gtk::ListBoxRow>().ok()) else {
            return glib::Propagation::Proceed;
        };
        let Some(id) = self.row_id(&row) else {
            return glib::Propagation::Proceed;
        };
        let index = row.index();
        self.service.dismiss(id);
        match self.list.row_at_index(index).or_else(|| self.list.row_at_index(index - 1)) {
            Some(next) => {
                self.list.select_row(Some(&next));
                next.grab_focus();
            }
            None => self.focus_first(),
        }
        glib::Propagation::Stop
    }

    fn focus_first(&self) {
        if let Some(row) = self.list.row_at_index(0) {
            self.list.select_row(Some(&row));
            row.grab_focus();
        } else if let Some((_, tile)) = self.toggles.iter().find(|(_, tile)| tile.is_visible()) {
            tile.grab_focus();
        }
    }

    fn refresh_toggles(&self) {
        for (cmd, tile) in &self.toggles {
            let state = self.toggle_state(cmd);
            tile.set_visible(state.is_some());
            if state == Some(true) {
                tile.add_css_class("on");
            } else {
                tile.remove_css_class("on");
            }
        }
    }

    /// Whether a toggle's command exists, and if so whether it is on. A bare `bar`
    /// toggles the bar, so it is asked to keep its current state instead.
    fn toggle_state(&self, cmd: &str) -> Option<bool> {
        if cmd == "bar" {
            let shown = self.shell.bars().first().is_some_and(crate::bar::Bar::is_shown);
            let keep = if shown { "show" } else { "hide" };
            return self.shell.run_command(&[cmd.into(), keep.into()]).ok().map(|_| shown);
        }
        let status = self.shell.run_command(&[cmd.into()]).ok()?;
        Some(status.split_whitespace().next() == Some("on"))
    }

    fn refresh_times(&self) {
        let now = Local::now();
        for (_, card) in self.rows.borrow().values() {
            card.refresh_time(now);
        }
    }

    fn opened(self: &Rc<Self>) {
        self.service.set_panel_open(true);
        self.refresh_toggles();
        self.refresh_times();
        let weak = Rc::downgrade(self);
        self.ticker.start(move || {
            if let Some(center) = weak.upgrade() {
                center.refresh_times();
            }
        });
        self.focus_first();
    }

    fn closed(&self) {
        self.service.set_panel_open(false);
        self.ticker.stop();
    }
}
