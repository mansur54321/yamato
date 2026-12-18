//! Notification history, newest first. Opening
//! it marks everything read. Up/Down move through the entries, Delete dismisses
//! one, Enter runs its default action.

use std::cell::{Cell, RefCell};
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
/// The list scrolls past this height.
const MAX_LIST_HEIGHT: i32 = 560;

struct Center {
    shell: Shell,
    service: Rc<Notifications>,
    list: gtk::ListBox,
    scroller: gtk::ScrolledWindow,
    empty: gtk::Box,
    total: gtk::Label,
    clear: gtk::Button,
    quiet: gtk::Button,
    rows: RefCell<HashMap<u32, (gtk::ListBoxRow, Card)>>,
    open: Cell<bool>,
    dirty: Cell<bool>,
    ticker: MinuteTicker,
}

pub fn register(shell: &Shell, service: &Rc<Notifications>) {
    let service = service.clone();
    shell.register_panel(NAME, move |shell| build(shell, &service));
}

fn build(shell: &Shell, service: &Rc<Notifications>) -> Panel {
    if shell.style().meta().layout() == crate::style::Layout::Ii {
        return crate::features::sidebar_right::history(shell);
    }
    let quiet = gtk::Button::builder().css_classes(["icon-button", "notif-quiet"]).build();
    let symbol = crate::util::icon("notifications_off");
    let text = gtk::Label::new(Some(t!("Quiet")));
    let row = gtk::Box::builder().spacing(5).halign(gtk::Align::Center).build();
    row.append(&symbol);
    row.append(&text);
    quiet.set_child(Some(&row));
    let weak = quiet.downgrade();
    let refresh = move |on: &bool| {
        let Some(button) = weak.upgrade() else { return glib::ControlFlow::Break };
        let hint = if *on { t!("Turn notifications on") } else { t!("Do not disturb") };
        symbol.set_label(if *on { "check" } else { "notifications_off" });
        button.set_tooltip_text(Some(hint));
        button.update_property(&[gtk::accessible::Property::Label(hint)]);
        crate::features::power::set_class(&button, "on", *on);
        glib::ControlFlow::Continue
    };
    refresh(&shell.dnd());
    shell.connect_dnd(refresh);
    let s = shell.clone();
    quiet.connect_clicked(move |_| s.set_dnd(!s.dnd()));
    crate::util::set_pointer(&quiet);

    let title = gtk::Label::builder()
        .label(t!("Notifications"))
        .css_classes(["panel-title"])
        .xalign(0.0)
        .hexpand(true)
        .build();
    let clear = gtk::Button::builder().child(&crate::util::icon("delete_sweep"))
        .tooltip_text(t!("Clear history")).css_classes(["icon-button", "notif-clear"]).build();
    let total = gtk::Label::builder().css_classes(["notif-total"]).build();
    let head = gtk::Box::builder().css_classes(["notif-center-head"]).build();
    head.append(&title);
    head.append(&total);
    head.append(&quiet);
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
    let bell = crate::util::icon("notifications");
    bell.add_css_class("notif-rest");
    empty.append(&bell);
    empty.append(&gtk::Label::builder().label(t!("No notifications")).css_classes(["dim"]).build());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["notif-center"])
        .build();
    for widget in [head.upcast_ref::<gtk::Widget>(), scroller.upcast_ref(), empty.upcast_ref()] {
        content.append(widget);
    }

    let center = Rc::new(Center {
        shell: shell.clone(),
        service: service.clone(),
        list,
        scroller,
        empty,
        total,
        clear,
        quiet,
        rows: RefCell::default(),
        open: Cell::new(false),
        dirty: Cell::new(true),
        ticker: MinuteTicker::default(),
    });
    center.connect();

    let panel = Panel::new(shell, NAME, Placement::TopRight, Reveal::Down, &content);
    let opened = center.clone();
    panel.connect_opened(move || opened.opened());
    let closed = center.clone();
    panel.connect_closed(move || closed.closed());
    panel.connect_hidden(move || center.hidden());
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
        let last_selected: Rc<RefCell<Option<gtk::ListBoxRow>>> = Rc::default();
        self.list.connect_row_selected(move |_, row| {
            let mut prev = last_selected.borrow_mut();
            if let Some(old) = prev.as_ref()
                && row != Some(old)
            {
                old.remove_css_class("selected");
            }
            if let Some(new) = row {
                new.add_css_class("selected");
            }
            *prev = row.cloned();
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
    }

    fn on_event(&self, event: &Event) {
        if !self.open.get() {
            if !matches!(event, Event::Read | Event::Panel(_)) {
                self.dirty.set(true);
            }
            return;
        }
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

    fn clear_rows(&self) {
        self.rows.borrow_mut().clear();
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
    }

    fn rebuild(&self) {
        self.clear_rows();
        for n in self.service.history() {
            self.add(&n, -1);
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
        let count = self.rows.borrow().len();
        let any = count > 0;
        self.total.set_label(&count.to_string());
        self.total.set_visible(any);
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
        } else {
            self.quiet.grab_focus();
        }
    }

    fn refresh_times(&self) {
        let now = Local::now();
        for (_, card) in self.rows.borrow().values() {
            card.refresh_time(now);
        }
    }

    fn opened(self: &Rc<Self>) {
        self.open.set(true);
        self.service.set_panel_open(true);
        self.service.ensure_icons();
        if self.dirty.replace(false) {
            self.rebuild();
        }
        if let Some(m) = self.shell.focused_monitor() {
            self.scroller.set_max_content_height((m.geometry().height() - 193).clamp(160, MAX_LIST_HEIGHT));
        }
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
        self.open.set(false);
        self.service.set_panel_open(false);
        self.ticker.stop();
    }

    fn hidden(&self) {
        if self.open.get() {
            return;
        }
        self.clear_rows();
        self.dirty.set(true);
        self.service.release_cached_icons();
        crate::util::trim_heap();
    }
}
