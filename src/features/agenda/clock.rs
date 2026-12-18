//! A minute ticker shared by everything that shows the time, and the bar clock.

use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, Timelike};
use gtk::{glib, prelude::*};

use super::dates;
use crate::app::Shell;
use crate::util::{self, Subscribers};

/// Fires just after every minute boundary. The delay is recomputed each time, so it
/// never drifts.
pub struct Ticker {
    subscribers: Subscribers<DateTime<Local>>,
}

impl Ticker {
    pub fn new() -> Rc<Self> {
        let ticker = Rc::new(Self { subscribers: Subscribers::default() });
        ticker.arm();
        ticker
    }

    fn arm(self: &Rc<Self>) {
        let now = Local::now();
        let into_minute =
            Duration::from_secs(u64::from(now.second())) + Duration::from_nanos(u64::from(now.nanosecond() % 1_000_000_000));
        // A few milliseconds late rather than early: GLib rounds the delay down to ms.
        let delay = Duration::from_secs(60).saturating_sub(into_minute) + Duration::from_millis(5);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(delay, move || {
            if let Some(ticker) = weak.upgrade() {
                ticker.subscribers.emit(&Local::now());
                ticker.arm();
            }
        });
    }

    pub fn connect(&self, f: impl Fn(&DateTime<Local>) -> glib::ControlFlow + 'static) {
        self.subscribers.add(f);
    }
}

pub fn module(shell: &Shell, ticker: &Ticker) -> gtk::Widget {
    let kanji = gtk::Label::builder().css_classes(["clock-kanji"]).build();
    let date = gtk::Label::builder().css_classes(["clock-date", "dim"]).build();
    // Two fixed slots roll once per minute with the existing ticker. The
    // stack measures both, so the bar stays put through the transition.
    let time = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideUp)
        .transition_duration(220)
        .valign(gtk::Align::Center)
        .build();
    for slot in ["a", "b"] {
        time.add_named(&gtk::Label::builder().css_classes(["clock-time", "pixel"]).build(), Some(slot));
    }
    let row = gtk::Box::builder().css_classes(["clock-row"]).build();
    row.append(&kanji);
    row.append(&date);
    row.append(&time);
    let button = gtk::Button::builder().css_classes(["module", "clock"]).child(&row).build();
    shell.anchor_panel("agenda", &button);
    let shell = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = shell.toggle_panel("agenda") {
            log::warn!("clock: {e}");
        }
    });

    let render = glib::clone!(
        #[weak]
        button,
        #[weak]
        kanji,
        #[weak]
        date,
        #[weak]
        time,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |now: &DateTime<Local>| {
            let day = now.date_naive();
            kanji.set_label(util::kanji_weekday(day.weekday()));
            date.set_label(&dates::short_date(day));
            let slot = if time.visible_child_name().as_deref() == Some("a") { "b" } else { "a" };
            if let Some(label) = time.child_by_name(slot).and_downcast::<gtk::Label>() {
                label.set_label(&dates::clock(*now));
                time.set_visible_child_name(slot);
            }
            button.set_tooltip_text(Some(&tc!(
                "date: weekday, day and month, year",
                "{}, {}, {}",
                dates::weekday(day),
                dates::long_date(day),
                day.year()
            )));
            glib::ControlFlow::Continue
        }
    );
    render(&Local::now());
    ticker.connect(render);
    button.upcast()
}
