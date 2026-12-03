//! One notification drawn as a card; popups and the rows of the centre share it.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::{DateTime, Local};
use gtk::{gio, glib, pango, prelude::*};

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
    image: gtk::Image,
    glyph: gtk::Label,
    time: gtk::Label,
    app: gtk::Label,
    summary: gtk::Label,
    body: gtk::Label,
    meter: Meter,
    actions: gtk::Box,
    chips: RefCell<Vec<(String, String)>>,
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
            .css_classes(["notif-glyph", "display"])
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
        let close = gtk::Button::builder()
            .label("×")
            .css_classes(["icon-button", "notif-close"])
            .tooltip_text("Close")
            .valign(gtk::Align::Center)
            .build();
        let header = gtk::Box::builder().css_classes(["notif-header"]).build();
        header.append(&app);
        header.append(&time);
        header.append(&close);

        let summary = wrapped(&["notif-summary"], 2);
        let body = wrapped(&["notif-body"], if kind == Kind::Popup { 4 } else { 3 });
        body.connect_activate_link(|_, uri| {
            open_link(uri);
            glib::Propagation::Stop
        });
        let meter = Meter::new();
        meter.add_css_class("notif-meter");
        meter.set_hexpand(true);
        meter.set_visible(false);

        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["notif-text"])
            .hexpand(true)
            .build();
        for widget in [header.upcast_ref::<gtk::Widget>(), summary.upcast_ref(), body.upcast_ref(), meter.upcast_ref()] {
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

        let (service, id) = (service.clone(), n.id);
        close.connect_clicked(move |_| service.dismiss(id));

        let card = Card(Rc::new(Inner {
            root,
            image,
            glyph,
            time,
            app,
            summary,
            body,
            meter,
            actions,
            chips: RefCell::default(),
            n: RefCell::new(n.clone()),
            on_action: Box::new(on_action),
        }));
        card.show(n);
        card
    }

    pub fn root(&self) -> &gtk::Box {
        &self.0.root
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
            IconState::Pending => return,
            IconState::Ready(Some(Icon::Texture(texture))) => {
                card.image.set_paintable(Some(texture));
                true
            }
            IconState::Ready(Some(Icon::Name(name))) => {
                card.image.set_icon_name(Some(name.as_str()));
                true
            }
            IconState::Ready(None) => {
                card.glyph.set_text(glyph(&n.category));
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
        self.0.time.set_text(&relative_time(time, now));
    }

    fn show_value(&self, value: Option<i32>) {
        let meter = &self.0.meter;
        let Some(value) = value else {
            meter.set_visible(false);
            return;
        };
        let fraction = f64::from(value) / 100.0;
        if meter.is_visible() {
            meter.animate_to(fraction);
        } else {
            meter.set_fraction(fraction);
            meter.set_visible(true);
        }
    }

    /// "default" is what a click on the card does, so it gets no button.
    fn show_chips(&self, actions: &[(String, String)]) {
        let wanted: Vec<(String, String)> = actions
            .iter()
            .filter(|(key, _)| key != "default")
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

/// Opens a link from a notification body. Tests run against the user's session,
/// so there it is only logged.
fn open_link(uri: &str) {
    if util::is_test() {
        log::info!("test mode: would open {uri}");
        return;
    }
    gtk::UriLauncher::new(uri).launch(None::<&gtk::Window>, None::<&gio::Cancellable>, |result| {
        if let Err(e) = result {
            log::warn!("cannot open a notification link: {e}");
        }
    });
}

/// The kanji shown when a notification brings no icon, from its category.
fn glyph(category: &str) -> &'static str {
    match category.split('.').next().unwrap_or_default() {
        "call" => "電",
        "device" => "機",
        "email" => "信",
        "im" => "話",
        "network" => "網",
        "presence" => "人",
        "transfer" => "送",
        _ => "知",
    }
}

fn relative_time(then: DateTime<Local>, now: DateTime<Local>) -> String {
    let seconds = (now - then).num_seconds();
    if seconds < 60 {
        return "now".into();
    }
    if seconds < 3600 {
        return format!("{} min ago", seconds / 60);
    }
    let (day, today) = (then.date_naive(), now.date_naive());
    if day == today {
        format!("{} h ago", seconds / 3600)
    } else if today.pred_opt() == Some(day) {
        "yesterday".into()
    } else {
        then.format("%d.%m").to_string()
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};

    use super::*;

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
    }

    #[test]
    fn category_glyphs() {
        assert_eq!(glyph("email.arrived"), "信");
        assert_eq!(glyph("im"), "話");
        assert_eq!(glyph("x-vendor.thing"), "知");
        assert_eq!(glyph(""), "知");
    }
}
