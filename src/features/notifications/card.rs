//! One notification drawn as a card; popups and the rows of the centre share it.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::{DateTime, Local};
use gtk::{glib, pango, prelude::*};

use super::icon::{Icon, IconState};
use super::markup;
use super::service::{Body, Notification, Notifications};
use crate::util;
use crate::widgets::Meter;

const MAX_CHIPS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Popup,
    Row,
}

struct Inner {
    root: gtk::Box,
    column: gtk::Box,
    image: gtk::Image,
    glyph: gtk::Label,
    time: gtk::Label,
    app: gtk::Label,
    summary: gtk::Label,
    body: gtk::Label,
    meter: RefCell<Option<Meter>>,
    actions: gtk::Box,
    reply: RefCell<Option<(gtk::Box, gtk::Entry)>>,
    chips: RefCell<Vec<(String, String)>>,
    service: Rc<Notifications>,
    n: RefCell<Rc<Notification>>,
    on_action: Box<dyn Fn(&str)>,
}

#[derive(Clone)]
pub struct Card(Rc<Inner>);

impl Card {
    /// `on_action` runs for the action buttons; the close button dismisses directly.
    pub fn new(
        service: &Rc<Notifications>,
        n: &Rc<Notification>,
        kind: Kind,
        on_action: impl Fn(&str) + 'static,
    ) -> Card {
        let image = gtk::Image::builder()
            .css_classes(["notif-icon"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .visible(false)
            .build();
        let glyph = gtk::Label::builder()
            .css_classes(["notif-glyph", "icon"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .visible(false)
            .build();
        // Fixed width: the centring hexpand of the icon must not reach the card.
        let slot = gtk::Box::builder()
            .css_classes(["notif-icon-slot"])
            .valign(gtk::Align::Start)
            .hexpand(false)
            // A picture (.photo) is cut to the slot's rounded corners.
            .overflow(gtk::Overflow::Hidden)
            .build();
        slot.append(&image);
        slot.append(&glyph);

        let app = label(&["notif-app", "dim"]);
        app.set_ellipsize(pango::EllipsizeMode::End);
        let time = label(&["notif-time", "dim"]);
        time.set_hexpand(true);
        let copy = gtk::Button::builder()
            .child(&util::icon("content_copy"))
            .css_classes(["icon-button", "notif-close"])
            .tooltip_text(t!("Copy text"))
            .valign(gtk::Align::Center)
            .build();
        util::set_pointer(&copy);
        let close = gtk::Button::builder()
            .child(&util::icon("close"))
            .css_classes(["icon-button", "notif-close"])
            .tooltip_text(t!("Close"))
            .valign(gtk::Align::Center)
            .build();
        util::set_pointer(&close);
        let header = gtk::Box::builder().css_classes(["notif-header"]).build();
        header.append(&app);
        header.append(&time);
        header.append(&copy);
        header.append(&close);

        let summary = wrapped(&["notif-summary"], 2);
        let default_lines = if kind == Kind::Popup { 4 } else { 3 };
        let body = wrapped(&["notif-body"], default_lines);
        body.connect_activate_link(|_, uri| {
            open_link(uri);
            glib::Propagation::Stop
        });
        // Clicking the body in the notification centre toggles full-text expansion.
        if kind == Kind::Row {
            let expanded = std::cell::Cell::new(false);
            let click_body = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_PRIMARY).build();
            let b_weak = body.downgrade();
            click_body.connect_released(move |_, _, _, _| {
                if let Some(lbl) = b_weak.upgrade() {
                    let full = !expanded.get();
                    expanded.set(full);
                    lbl.set_lines(if full { -1 } else { default_lines });
                    lbl.set_ellipsize(if full { pango::EllipsizeMode::None } else { pango::EllipsizeMode::End });
                }
            });
            body.add_controller(click_body);
        }
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["notif-text"])
            .hexpand(true)
            .build();
        for widget in [header.upcast_ref::<gtk::Widget>(), summary.upcast_ref(), body.upcast_ref()] {
            column.append(widget);
        }
        let main = gtk::Box::builder().css_classes(["notif-main"]).build();
        main.append(&slot);
        main.append(&column);
        let actions = gtk::Box::builder()
            .css_classes(["notif-actions"])
            .homogeneous(true)
            .visible(false)
            .build();

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes([if kind == Kind::Popup { "notif-card" } else { "notif-entry" }])
            .build();
        root.append(&main);
        root.append(&actions);

        let (svc_close, id) = (service.clone(), n.id);
        close.connect_clicked(move |_| svc_close.dismiss(id));

        let card = Card(Rc::new(Inner {
            root,
            column,
            image,
            glyph,
            time,
            app,
            summary,
            body,
            meter: RefCell::new(None),
            actions,
            reply: RefCell::new(None),
            chips: RefCell::default(),
            service: service.clone(),
            n: RefCell::new(n.clone()),
            on_action: Box::new(on_action),
        }));
        let c_weak = Rc::downgrade(&card.0);
        copy.connect_clicked(move |btn| {
            let Some(inner) = c_weak.upgrade() else { return };
            let n = inner.n.borrow();
            let plain = clipboard_text(&n.summary, &n.body);
            util::spawn_argv(&["wl-copy", "--", plain.trim()]);
            btn.set_child(Some(&util::icon("check")));
            let b = btn.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
                if let Some(b) = b.upgrade() {
                    b.set_child(Some(&util::icon("content_copy")));
                }
            });
        });
        card.show(n);
        card
    }

    pub fn root(&self) -> &gtk::Box {
        &self.0.root
    }

    pub fn reply_entry(&self) -> Option<gtk::Entry> {
        self.0.reply.borrow().as_ref().map(|(_, e)| e.clone())
    }

    pub fn notification(&self) -> Rc<Notification> {
        self.0.n.borrow().clone()
    }

    /// Fills the card; also used when the notification is replaced in place.
    pub fn show(&self, n: &Rc<Notification>) {
        let card = &self.0;
        *card.n.borrow_mut() = n.clone();
        if n.critical() {
            card.root.add_css_class("critical");
        } else {
            card.root.remove_css_class("critical");
        }
        card.app.set_text(&n.app_name);
        card.summary.set_text(&markup::first_lines(&n.summary, card.summary.lines() as usize, false));
        card.summary.set_visible(!n.summary.is_empty());
        let lines = card.body.lines() as usize;
        match &n.body {
            Body::Markup(text) => card.body.set_markup(&markup::first_lines(text, lines, true)),
            Body::Plain(text) => card.body.set_text(&markup::first_lines(text, lines, false)),
        }
        card.body.set_visible(!n.body.is_empty());
        self.show_value(n.value);
        self.show_chips(&n.actions);
        self.refresh_time(Local::now());
        self.set_icon(n);
    }

    /// While a new icon is still decoding the previous one stays.
    pub fn set_icon(&self, n: &Notification) {
        let card = &self.0;
        let image = match &*n.icon.borrow() {
            IconState::Pending | IconState::Deferred(_) => return,
            IconState::Ready(Some(Icon::Texture(texture))) => {
                card.image.set_paintable(Some(texture));
                true
            }
            IconState::Ready(Some(Icon::Name(name))) if !name.starts_with("dialog-")
                && gtk::IconTheme::for_display(&card.image.display()).has_icon(name) => {
                card.image.set_icon_name(Some(name.as_str()));
                true
            }
            IconState::Ready(icon) => {
                let symbol = match icon {
                    Some(Icon::Name(name)) if name == "dialog-error" => "error",
                    Some(Icon::Name(name)) if name == "dialog-warning" => "warning",
                    Some(Icon::Name(name)) if name == "dialog-information" => "info",
                    _ if n.critical() => "release_alert",
                    _ => glyph(&n.category),
                };
                card.glyph.set_text(symbol);
                false
            }
        };
        card.image.set_visible(image);
        card.glyph.set_visible(!image);
        if let Some(slot) = card.image.parent() {
            let photo = matches!(&*n.icon.borrow(), IconState::Ready(Some(Icon::Texture(_))));
            if photo { slot.add_css_class("photo") } else { slot.remove_css_class("photo") }
        }
    }

    pub fn refresh_time(&self, now: DateTime<Local>) {
        let time = self.0.n.borrow().time;
        let text = relative_time(time, now);
        if self.0.time.text() != text {
            self.0.time.set_text(&text);
        }
    }

    fn show_value(&self, value: Option<i32>) {
        let Some(value) = value else {
            if let Some(meter) = self.0.meter.borrow().as_ref() {
                meter.set_visible(false);
            }
            return;
        };
        let meter = self.0.meter.borrow_mut().get_or_insert_with(|| {
            let meter = Meter::new();
            meter.add_css_class("notif-meter");
            meter.set_hexpand(true);
            meter.set_visible(false);
            self.0.column.append(&meter);
            meter
        }).clone();
        let fraction = f64::from(value) / 100.0;
        if meter.is_visible() {
            meter.animate_to(fraction);
        } else {
            meter.set_fraction(fraction);
            meter.set_visible(true);
        }
    }

    /// "default" is what a click on the card does, and "inline-reply" gets the
    /// inline text box; the rest become action chips.
    fn show_chips(&self, actions: &[(String, String)]) {
        let reply_label = actions.iter().find(|(k, _)| k == "inline-reply").map(|(_, l)| l.as_str());
        if let Some(lbl) = reply_label {
            let mut slot = self.0.reply.borrow_mut();
            let (row, entry) = slot.get_or_insert_with(|| {
                let entry = gtk::Entry::builder()
                    .placeholder_text(t!("Reply…"))
                    .hexpand(true)
                    .css_classes(["set-entry", "notif-reply-entry"])
                    .build();
                let send = gtk::Button::builder()
                    .child(&util::icon("send"))
                    .tooltip_text(t!("Send reply"))
                    .css_classes(["chip", "notif-reply-send"])
                    .build();
                util::set_pointer(&send);
                let row = gtk::Box::builder().css_classes(["notif-reply-row"]).build();
                row.append(&entry);
                row.append(&send);
                self.0.root.append(&row);
                let send_reply = {
                    let (svc, c_weak) = (self.0.service.clone(), Rc::downgrade(&self.0));
                    Rc::new(move || {
                        let Some(inner) = c_weak.upgrade() else { return };
                        let Some((_, entry)) = inner.reply.borrow().as_ref().cloned() else { return };
                        let text = entry.text();
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            return;
                        }
                        let id = inner.n.borrow().id;
                        entry.set_text("");
                        svc.reply(id, trimmed);
                    })
                };
                let s1 = send_reply.clone();
                entry.connect_activate(move |_| s1());
                send.connect_clicked(move |_| send_reply());
                (row, entry)
            });
            let ph = if lbl.is_empty() { t!("Reply…") } else { lbl };
            entry.set_placeholder_text(Some(ph));
            row.set_visible(true);
        } else if let Some((row, _)) = self.0.reply.borrow().as_ref() {
            row.set_visible(false);
        }
        let wanted: Vec<(String, String)> = actions
            .iter()
            .filter(|(key, _)| key != "default" && key != "inline-reply")
            .take(MAX_CHIPS)
            .cloned()
            .collect();
        if *self.0.chips.borrow() == wanted {
            return;
        }
        let row = &self.0.actions;
        while let Some(child) = row.first_child() {
            row.remove(&child);
        }
        for (key, text) in &wanted {
            let text = gtk::Label::builder().label(text.as_str()).ellipsize(pango::EllipsizeMode::End).build();
            let button = gtk::Button::builder().child(&text).css_classes(["chip", "notif-action"]).build();
            let (card, key) = (Rc::downgrade(&self.0), key.clone());
            button.connect_clicked(move |_| {
                if let Some(card) = card.upgrade() {
                    (card.on_action)(&key);
                }
            });
            row.append(&button);
        }
        row.set_visible(!wanted.is_empty());
        *self.0.chips.borrow_mut() = wanted;
    }
}

fn label(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().xalign(0.0).build();
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn wrapped(classes: &[&str], lines: i32) -> gtk::Label {
    let label = label(classes);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_lines(lines);
    label
}

/// Opens a link from a notification body in its own app.slice scope.
fn open_link(uri: &str) {
    util::open_uri(uri);
}

/// Fall back to a category mark for notifications without an application icon.
fn glyph(category: &str) -> &'static str {
    match category.split('.').next().unwrap_or_default() {
        "call" => "call",
        "device" => "devices",
        "email" => "mail",
        "im" => "chat",
        "network" => "language",
        "presence" => "person",
        "transfer" => "swap_vert",
        _ => "notifications",
    }
}

fn clipboard_text(summary: &str, body: &Body) -> String {
    let body = match body {
        Body::Markup(m) => markup::plain(m),
        Body::Plain(t) => t.clone(),
    };
    [summary, body.as_str()].into_iter().filter(|v| !v.is_empty()).collect::<Vec<_>>().join("\n")
}

fn relative_time(then: DateTime<Local>, now: DateTime<Local>) -> String {
    let seconds = (now - then).num_seconds();
    if seconds < 60 {
        return t!("now").into();
    }
    if seconds < 3600 {
        return t!("{} min ago", seconds / 60);
    }
    let (day, today) = (then.date_naive(), now.date_naive());
    if day == today {
        t!("{} h ago", seconds / 3600)
    } else if today.pred_opt() == Some(day) {
        t!("yesterday").into()
    } else {
        then.format("%d.%m").to_string()
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};

    use super::*;

    #[test]
    fn copy_has_the_same_text_as_the_visible_body() {
        let body = Body::from_client("<b>План</b> &amp; задачи<br>Пятница");
        assert_eq!(clipboard_text("Сегодня", &body), "Сегодня\nПлан & задачи\nПятница");
        assert_eq!(clipboard_text("", &Body::Plain("a < b".into())), "a < b");
    }

    #[test]
    fn relative_times() {
        let at = |d, h, m| Local.with_ymd_and_hms(2026, 10, d, h, m, 0).single().expect("local time");
        let now = at(22, 12, 0);
        assert_eq!(relative_time(now - Duration::seconds(59), now), "now");
        assert_eq!(relative_time(now + Duration::seconds(30), now), "now");
        assert_eq!(relative_time(at(22, 11, 55), now), "5 min ago");
        assert_eq!(relative_time(at(22, 11, 0), now), "1 h ago");
        assert_eq!(relative_time(at(22, 9, 59), now), "2 h ago");
        assert_eq!(relative_time(at(21, 23, 0), at(22, 1, 0)), "yesterday");
        assert_eq!(relative_time(at(21, 8, 0), now), "yesterday");
        assert_eq!(relative_time(at(19, 8, 0), now), "19.10");
        crate::i18n::with_lang("ru", || {
            assert_eq!(relative_time(now - Duration::seconds(59), now), "сейчас");
            assert_eq!(relative_time(at(22, 11, 55), now), "5 мин назад");
            assert_eq!(relative_time(at(22, 9, 59), now), "2 ч назад");
            assert_eq!(relative_time(at(21, 8, 0), now), "вчера");
        });
    }

    #[test]
    fn category_glyphs() {
        assert_eq!(glyph("email.arrived"), "mail");
        assert_eq!(glyph("im"), "chat");
        assert_eq!(glyph("x-vendor.thing"), "notifications");
        assert_eq!(glyph(""), "notifications");
    }
}
