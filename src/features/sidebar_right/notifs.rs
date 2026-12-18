//! ii's notification list: one card per app, newest app first. A collapsed group
//! shows two one-line entries; expanding it (the count button, a left or right
//! click) shows every notification in full with its actions. Middle click
//! dismisses the group. Below: silent mode, the count, clear all.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use chrono::{DateTime, Local};
use gtk::{gdk, glib, pango, prelude::*};

use crate::app::Shell;
use crate::features::notifications::{Body, Event, Icon, IconState, Notification, Notifications};
use crate::features::power::set_class;
use crate::util;

pub struct Notifs {
    root: gtk::Box,
    list: gtk::Box,
    empty: gtk::Box,
    scroll: gtk::ScrolledWindow,
    count: gtk::Label,
    clear: gtk::Button,
    service: Option<Rc<Notifications>>,
    expanded: RefCell<HashSet<String>>,
    time_labels: RefCell<Vec<(DateTime<Local>, gtk::Label)>>,
    open: Cell<bool>,
    dirty: Cell<bool>,
}

impl Notifs {
    pub fn new(shell: &Shell) -> Rc<Self> {
        let service = shell.get::<Notifications>();
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sbr-notif-list"])
            .spacing(3)
            .valign(gtk::Align::Start)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .build();
        let empty = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sbr-notif-empty"])
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .vexpand(true)
            .spacing(5)
            .build();
        let bell = util::icon("notifications_active");
        bell.add_css_class("sbr-empty-icon");
        empty.append(&bell);
        empty.append(&gtk::Label::new(Some(t!("No notifications"))));

        // The footer: silent, a disabled count pill, clear.
        let silent = footer_button("notifications_paused", t!("Quiet"));
        let count = gtk::Label::builder().css_classes(["sbr-notif-count"]).hexpand(true).build();
        let clear = footer_button("delete_sweep", t!("Clear all"));
        let footer = gtk::Box::builder().css_classes(["sbr-notif-footer"]).spacing(5).build();
        footer.append(&silent);
        footer.append(&count);
        footer.append(&clear);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sbr-notifs"])
            .vexpand(true)
            .spacing(5)
            .build();
        root.append(&scroll);
        root.append(&empty);
        root.append(&footer);

        let s = shell.clone();
        silent.connect_clicked(move |_| s.set_dnd(!s.dnd()));
        set_class(&silent, "on", shell.dnd());
        let weak = silent.downgrade();
        shell.connect_dnd(move |dnd| match weak.upgrade() {
            Some(b) => {
                set_class(&b, "on", *dnd);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });

        let notifs = Rc::new(Notifs {
            root,
            list,
            empty,
            scroll,
            count,
            clear: clear.clone(),
            service: service.clone(),
            expanded: RefCell::default(),
            time_labels: RefCell::default(),
            open: Cell::new(false),
            dirty: Cell::new(true),
        });
        if let Some(service) = service {
            let svc = service.clone();
            clear.connect_clicked(move |_| svc.clear());
            let weak = Rc::downgrade(&notifs);
            service.subscribe(move |event| {
                let Some(n) = weak.upgrade() else { return glib::ControlFlow::Break };
                if !matches!(event, Event::Read | Event::Panel(_)) {
                    if n.open.get() {
                        n.render();
                    } else {
                        n.dirty.set(true);
                    }
                }
                glib::ControlFlow::Continue
            });
        } else {
            clear.set_sensitive(false);
        }
        notifs
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn opened(self: &Rc<Self>) {
        self.open.set(true);
        if let Some(s) = &self.service {
            s.set_panel_open(true);
            s.ensure_icons();
        }
        if self.dirty.get() {
            self.render();
        } else {
            self.refresh_times();
        }
    }

    pub fn closed(&self) {
        self.open.set(false);
        if let Some(s) = &self.service {
            s.set_panel_open(false);
        }
    }

    pub fn hidden(&self) {
        if self.open.get() {
            return;
        }
        self.time_labels.borrow_mut().clear();
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.dirty.set(true);
        if let Some(s) = &self.service {
            s.release_cached_icons();
        }
        crate::util::trim_heap();
    }

    pub fn refresh_times(&self) {
        let now = Local::now();
        for (time, label) in self.time_labels.borrow().iter() {
            let text = relative_time(*time, now);
            if label.label() != text {
                label.set_label(&text);
            }
        }
    }

    /// Rebuilds the list; cheap at the size a history reaches.
    pub fn render(self: &Rc<Self>) {
        self.dirty.set(false);
        self.time_labels.borrow_mut().clear();
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let history = self.service.as_ref().map(|s| s.history()).unwrap_or_default();
        // Groups in order of their newest notification; history is newest first.
        let mut groups: Vec<(String, Vec<Rc<Notification>>)> = Vec::new();
        for n in history.iter() {
            match groups.iter_mut().find(|(app, _)| *app == n.app_name) {
                Some((_, list)) => list.push(n.clone()),
                None => groups.push((n.app_name.clone(), vec![n.clone()])),
            }
        }
        self.expanded.borrow_mut().retain(|app| groups.iter().any(|(a, _)| a == app));
        let now = Local::now();
        for (app, list) in &groups {
            self.list.append(&self.group(app, list, now));
        }
        let total = history.len();
        self.scroll.set_visible(total > 0);
        self.empty.set_visible(total == 0);
        self.clear.set_sensitive(total > 0);
        let label = match total {
            0 => String::new(),
            1 => "1 notification".into(),
            n => format!("{n} notifications"),
        };
        self.count.set_label(&label);
    }

    fn group(self: &Rc<Self>, app: &str, list: &[Rc<Notification>], now: DateTime<Local>) -> gtk::Box {
        let expanded = self.expanded.borrow().contains(app);
        let multiple = list.len() > 1;
        let newest = &list[0];

        let title = gtk::Label::builder()
            .label(if multiple || newest.summary.is_empty() { app } else { &newest.summary })
            .css_classes([if multiple { "sbr-notif-app" } else { "sbr-notif-title" }])
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let time = gtk::Label::builder()
            .label(relative_time(newest.time, now))
            .css_classes(["sbr-notif-time"])
            .hexpand(true)
            .xalign(0.0)
            .build();
        self.time_labels.borrow_mut().push((newest.time, time.clone()));
        let arrow = util::icon(if expanded { "keyboard_arrow_up" } else { "keyboard_arrow_down" });
        let expand_inner = gtk::Box::builder().spacing(2).build();
        if multiple {
            expand_inner.append(&gtk::Label::builder().label(list.len().to_string()).css_classes(["sbr-notif-n"]).build());
        }
        expand_inner.append(&arrow);
        let expand = gtk::Button::builder().child(&expand_inner).css_classes(["sbr-notif-expand"]).valign(gtk::Align::Center).build();
        let top = gtk::Box::builder().spacing(5).build();
        top.append(&title);
        top.append(&gtk::Label::builder().label("•").css_classes(["sbr-notif-time"]).build());
        top.append(&time);
        top.append(&expand);

        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).spacing(3).build();
        column.append(&top);
        let shown = if expanded { list.len() } else { list.len().min(2) };
        for (i, n) in list[..shown].iter().enumerate() {
            let item: gtk::Widget = if expanded { self.full_item(n, multiple).upcast() } else { brief_item(n, multiple).upcast() };
            if !expanded && i == 1 && list.len() > 2 {
                item.set_opacity(0.5);
            }
            column.append(&item);
        }

        let group = gtk::Box::builder().css_classes(["sbr-notif-group"]).spacing(10).build();
        set_class(&group, "expanded", expanded);
        set_class(&group, "critical", list.iter().any(|n| n.critical()));
        group.append(&app_icon(newest));
        group.append(&column);

        let weak = Rc::downgrade(self);
        let key = app.to_owned();
        let toggle = Rc::new(move || {
            let Some(n) = weak.upgrade() else { return };
            {
                let mut set = n.expanded.borrow_mut();
                if !set.remove(&key) {
                    set.insert(key.clone());
                }
            }
            n.render();
        });
        let t = toggle.clone();
        expand.connect_clicked(move |_| t());
        let click = gtk::GestureClick::builder().button(0).build();
        let ids: Vec<u32> = list.iter().map(|n| n.id).collect();
        let service = self.service.clone();
        click.connect_released(move |g, _, _, _| match g.current_button() {
            gdk::BUTTON_MIDDLE => {
                if let Some(s) = &service {
                    ids.iter().for_each(|id| s.dismiss(*id));
                }
            }
            _ => toggle(),
        });
        group.add_controller(click);
        group
    }

    /// An expanded entry: summary, the whole body, close / actions / copy.
    fn full_item(self: &Rc<Self>, n: &Rc<Notification>, multiple: bool) -> gtk::Box {
        let item = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sbr-notif-item", "full"]).spacing(3).build();
        if multiple && !n.summary.is_empty() {
            item.append(&gtk::Label::builder().label(&n.summary).css_classes(["sbr-notif-summary"]).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build());
        }
        if !n.body.is_empty() {
            let body = gtk::Label::builder().css_classes(["sbr-notif-body"]).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
            match &n.body {
                Body::Markup(m) => {
                    body.set_markup(m);
                    body.connect_activate_link(|_, uri| {
                        util::open_uri(uri);
                        glib::Propagation::Stop
                    });
                }
                Body::Plain(t) => body.set_text(t),
            }
            item.append(&body);
        }
        let actions = gtk::Box::builder().css_classes(["sbr-notif-actions"]).spacing(5).homogeneous(true).build();
        let close = action_button(Some("close"), None);
        let (svc, id) = (self.service.clone(), n.id);
        close.connect_clicked(move |_| {
            if let Some(s) = &svc {
                s.dismiss(id);
            }
        });
        actions.append(&close);
        for (key, label) in n.actions.iter().filter(|(k, _)| k != "default") {
            let b = action_button(None, Some(label));
            let (svc, key) = (self.service.clone(), key.clone());
            b.connect_clicked(move |_| {
                if let Some(s) = &svc {
                    s.invoke(id, &key);
                }
            });
            actions.append(&b);
        }
        let copy = action_button(Some("content_copy"), None);
        let text = format!("{}\n{}", n.summary, plain(&n.body));
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(text.trim());
            if let Some(icon) = b.child().and_downcast::<gtk::Label>() {
                icon.set_label("inventory");
            }
        });
        actions.append(&copy);
        item.append(&actions);
        if n.has_default() {
            let click = gtk::GestureClick::new();
            let svc = self.service.clone();
            click.connect_released(move |g, _, _, _| {
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(s) = &svc {
                    s.invoke(id, "default");
                }
            });
            item.add_controller(click);
        }
        item
    }
}

/// A collapsed entry: "summary body" on one line, the body dimmer.
fn brief_item(n: &Notification, multiple: bool) -> gtk::Label {
    let body = glib::markup_escape_text(&plain(&n.body).replace('\n', " "));
    let markup = if multiple && !n.summary.is_empty() {
        format!("{}  <span alpha=\"70%\">{body}</span>", glib::markup_escape_text(&n.summary))
    } else {
        format!("<span alpha=\"70%\">{body}</span>")
    };
    gtk::Label::builder()
        .use_markup(true)
        .label(markup)
        .css_classes(["sbr-notif-item"])
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .build()
}

fn plain(body: &Body) -> String {
    match body {
        Body::Plain(t) => t.clone(),
        // Markup Pango refuses (an <a> with attributes it does not know) still loses its tags.
        Body::Markup(m) => pango::parse_markup(m, '\0')
            .map(|(_, t, _)| t.to_string())
            .unwrap_or_else(|_| crate::features::notifications::plain_text(m)),
    }
}

/// The app's icon in a circle, ii's Material glyph when there is none.
fn app_icon(n: &Notification) -> gtk::Widget {
    let frame = gtk::Box::builder().css_classes(["sbr-notif-icon"]).valign(gtk::Align::Start).build();
    let image = match &*n.icon.borrow() {
        IconState::Ready(Some(Icon::Texture(t))) => Some(gtk::Image::from_paintable(Some(t))),
        IconState::Ready(Some(Icon::Name(name))) => Some(gtk::Image::from_icon_name(name)),
        _ => None,
    };
    match image {
        Some(image) => {
            image.set_pixel_size(38);
            image.set_overflow(gtk::Overflow::Hidden);
            frame.append(&image);
        }
        None => {
            let glyph = util::icon(if n.critical() { "release_alert" } else { "chat" });
            glyph.set_halign(gtk::Align::Center);
            glyph.set_width_request(38);
            frame.append(&glyph);
        }
    }
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.set_hexpand(false);
    frame.upcast()
}

fn footer_button(icon: &str, tip: &str) -> gtk::Button {
    gtk::Button::builder().child(&util::icon(icon)).css_classes(["sbr-notif-footer-button"]).tooltip_text(tip).build()
}

fn action_button(icon: Option<&str>, label: Option<&str>) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["sbr-notif-action"]).build();
    match (icon, label) {
        (Some(icon), _) => b.set_child(Some(&util::icon(icon))),
        (None, Some(label)) => b.set_child(Some(&gtk::Label::builder().label(label).ellipsize(pango::EllipsizeMode::End).build())),
        _ => {}
    }
    b
}

/// ii's NotificationUtils.getFriendlyNotifTimeString.
fn relative_time(time: DateTime<Local>, now: DateTime<Local>) -> String {
    let secs = (now - time).num_seconds();
    if secs < 60 {
        return t!("now").into();
    }
    if time.date_naive() == now.date_naive() {
        let hours = secs / 3600;
        return if hours > 0 { t!("{} h", hours) } else { t!("{} min", secs / 60) };
    }
    if now.date_naive().pred_opt() == Some(time.date_naive()) {
        return t!("yesterday").into();
    }
    crate::features::agenda::dates::long_date(time.date_naive())
}

#[cfg(test)]
mod tests {
    use super::relative_time;
    use chrono::{Duration, Local, TimeZone};

    #[test]
    fn times_read_like_ii() {
        let now = Local.with_ymd_and_hms(2026, 10, 26, 15, 0, 0).unwrap();
        assert_eq!(relative_time(now - Duration::seconds(20), now), "now");
        assert_eq!(relative_time(now - Duration::minutes(5), now), "5 min");
        assert_eq!(relative_time(now - Duration::hours(3), now), "3 h");
        assert_eq!(relative_time(now - Duration::hours(20), now), "yesterday");
        assert_eq!(relative_time(now - Duration::days(5), now), "October 21");
        crate::i18n::with_lang("ru", || {
            assert_eq!(relative_time(now - Duration::seconds(20), now), "сейчас");
            assert_eq!(relative_time(now - Duration::minutes(5), now), "5 мин");
            assert_eq!(relative_time(now - Duration::hours(3), now), "3 ч");
            assert_eq!(relative_time(now - Duration::hours(20), now), "вчера");
            assert_eq!(relative_time(now - Duration::days(5), now), "21 октября");
        });
    }
}
