//! Notification server, popups, the notification centre and its bar indicator.

mod card;
mod center;
mod icon;
mod markup;
mod popups;
mod server;
mod service;
mod store;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use chrono::{Local, Timelike};
use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::util;
pub use icon::{Icon, IconState};
pub use markup::plain as plain_text;
pub use service::{Body, Event, Notification, Notifications};

pub fn init(shell: &Shell) {
    let service = Notifications::new(shell);
    shell.provide(service.clone());
    store::attach(&service);
    popups::init(shell, &service);
    center::register(shell, &service);
    server::start(&service);
    let commands = service.clone();
    shell.register_command(
        "notifications",
        "[clear|list]  history status, clear the history or list it",
        move |_, args| match args {
            [] => Ok(commands.status()),
            [arg] if arg == "clear" => {
                let count = commands.history().len();
                commands.clear();
                Ok(format!("cleared {count}"))
            }
            [arg] if arg == "list" => Ok(commands
                .history()
                .iter()
                .map(|n| format!("{}\t{}\t{}", n.id, n.app_name, n.summary.replace('\n', " ")))
                .collect::<Vec<_>>()
                .join("\n")),
            _ => Err("usage: notifications [clear|list]".into()),
        },
    );
}

/// Unread count and the do-not-disturb glyph; hidden while both are empty. A click
/// toggles the centre.
pub fn indicator(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(service) = shell.get::<Notifications>() else {
        return util::placeholder("indicator");
    };
    let dnd = gtk::Label::builder().label("静").css_classes(["notif-dnd", "display"]).build();
    let count = gtk::Label::builder()
        .css_classes(["badge", "pixel", "notif-count"])
        .valign(gtk::Align::Center)
        .build();
    let content = gtk::Box::builder().css_classes(["notif-indicator-box"]).build();
    content.append(&dnd);
    content.append(&count);
    let button = gtk::Button::builder()
        .child(&content)
        .css_classes(["module", "notif-indicator"])
        .tooltip_text(t!("Notifications"))
        .build();
    shell.anchor_panel(center::NAME, &button);
    util::set_pointer(&button);
    let clicked = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = clicked.toggle_panel(center::NAME) {
            log::warn!("{e}");
        }
    });
    // Right click toggles Do Not Disturb right from the bar.
    let rclick = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let s_dnd = shell.clone();
    rclick.connect_pressed(move |_, _, _, _| {
        let next = !s_dnd.dnd();
        s_dnd.set_dnd(next);
        s_dnd.osd().show("静", if next { t!("Notifications muted") } else { t!("Notifications on") }, None);
    });
    button.add_controller(rclick);

    let update: Rc<dyn Fn() -> glib::ControlFlow> = {
        let (shell, service) = (shell.clone(), Rc::downgrade(&service));
        let (button, dnd, count) = (button.downgrade(), dnd.downgrade(), count.downgrade());
        Rc::new(move || {
            let (Some(service), Some(button), Some(dnd), Some(count)) =
                (service.upgrade(), button.upgrade(), dnd.upgrade(), count.upgrade())
            else {
                return glib::ControlFlow::Break;
            };
            let unread = service.unread();
            let text = if unread > 99 { "99+".to_owned() } else { unread.to_string() };
            if count.label() != text { count.set_label(&text); }
            count.set_visible(unread > 0);
            dnd.set_visible(shell.dnd());
            button.set_visible(unread > 0 || shell.dnd());
            glib::ControlFlow::Continue
        })
    };
    update();
    let on_event = update.clone();
    service.subscribe(move |event| match event {
        Event::Added(_) | Event::Replaced(_) | Event::Removed(_) | Event::Read => on_event(),
        Event::Icon(_) | Event::Panel(_) => glib::ControlFlow::Continue,
    });
    shell.connect_dnd(move |_| update());
    button.upcast()
}

/// Calls back on every minute boundary while started: relative times only change
/// then, so nothing wakes up in between or while no card shows a time.
#[derive(Default)]
struct MinuteTicker(Rc<TickerState>);

#[derive(Default)]
struct TickerState {
    source: RefCell<Option<glib::SourceId>>,
    running: Cell<bool>,
}

impl MinuteTicker {
    fn start(&self, f: impl Fn() + 'static) {
        if !self.0.running.replace(true) {
            schedule(&self.0, Rc::new(f));
        }
    }

    fn stop(&self) {
        self.0.running.set(false);
        if let Some(source) = self.0.source.take() {
            source.remove();
        }
    }
}

fn schedule(state: &Rc<TickerState>, f: Rc<dyn Fn()>) {
    let weak = Rc::downgrade(state);
    let source = glib::timeout_add_local_once(until_next_minute(), move || {
        let Some(state) = weak.upgrade() else { return };
        state.source.take();
        f();
        if state.running.get() {
            schedule(&state, f);
        }
    });
    *state.source.borrow_mut() = Some(source);
}

fn until_next_minute() -> Duration {
    let now = Local::now();
    let into = Duration::from_secs(u64::from(now.second())) + Duration::from_nanos(u64::from(now.nanosecond() % 1_000_000_000));
    Duration::from_secs(60).saturating_sub(into) + Duration::from_millis(50)
}
