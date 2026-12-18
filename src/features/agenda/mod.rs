//! Clock and calendar, Todoist and Google Calendar agenda, the DMC style rank and
//! Devil Trigger, a focus timer.

mod clock;
mod data;
pub(crate) mod dates;
mod dt;
mod flash;
pub(crate) mod google;
mod grid;
mod login;
pub(crate) mod net;
mod next;
mod notes;
mod panel;
pub(super) mod rank;
mod todoist;
pub(crate) mod widgets;

use std::process::ExitCode;

use std::rc::Rc;

use gtk::{gdk, glib};

use crate::app::Shell;
use crate::util;
pub(crate) use clock::Ticker;
pub(crate) use data::{Agenda, Status};
pub use notes::board as paper_notes;
use dt::DevilTrigger;

pub fn init(shell: &Shell) {
    let ticker = Ticker::new();
    let agenda = Agenda::new(shell, &ticker, rank::thresholds());
    let dt = DevilTrigger::new(shell);
    shell.provide(ticker.clone());
    shell.provide(agenda.clone());
    shell.provide(dt.clone());

    // `[agenda]` changed: new thresholds count at once, new calendars are fetched.
    let weak = Rc::downgrade(&agenda);
    let calendars = std::cell::RefCell::new(google_calendars());
    crate::config::connect_changed(move || {
        let Some(agenda) = weak.upgrade() else { return glib::ControlFlow::Break };
        agenda.set_thresholds(rank::thresholds());
        let now = google_calendars();
        if *calendars.borrow() != now {
            calendars.replace(now);
            agenda.refresh();
        }
        glib::ControlFlow::Continue
    });

    let (a, t) = (agenda.clone(), ticker);
    shell.register_panel("agenda", move |shell| panel::build(shell, &a, &t));

    let a_cmd = agenda.clone();
    shell.register_command(
        "agenda",
        "[refresh|fake]  data status; refresh fetches now; fake shows sample data (test mode only)",
        move |_, args| match args {
            [] => Ok(a_cmd.status_line()),
            [verb] if verb == "refresh" => {
                a_cmd.refresh();
                Ok(a_cmd.status_line())
            }
            [verb] if verb == "fake" => {
                if !util::is_test() {
                    return Err("agenda fake works only in test mode".into());
                }
                a_cmd.load_fake();
                Ok(a_cmd.status_line())
            }
            _ => Err("usage: agenda [refresh|fake]".into()),
        },
    );
    shell.register_command(
        "todo",
        "add <text>  add a task due today",
        move |_, args| match args {
            [verb, rest @ ..] if verb == "add" => {
                let text = rest.join(" ");
                let text = text.trim();
                if text.is_empty() {
                    return Err("usage: todo add <text>".into());
                }
                agenda.add_task(text);
                Ok(format!("added: {text}"))
            }
            _ => Err("usage: todo add <text>".into()),
        },
    );
    shell.register_command(
        "dt",
        "[on|off|toggle] [minutes]  Devil Trigger: DND and a countdown (default 25 min)",
        move |_, args| Ok(dt.run(dt::parse(args)?)),
    );
}

/// `yamato google-login`.
pub fn google_login() -> ExitCode {
    login::run()
}

pub fn clock(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    match shell.get::<Ticker>() {
        Some(ticker) => clock::module(shell, &ticker),
        None => util::placeholder("clock"),
    }
}

pub fn next_up(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    match (shell.get::<Agenda>(), shell.get::<Ticker>()) {
        (Some(agenda), Some(ticker)) => next::module(shell, &agenda, &ticker),
        _ => util::placeholder("next_up"),
    }
}

pub fn rank(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    match (shell.get::<Agenda>(), shell.get::<DevilTrigger>()) {
        (Some(agenda), Some(dt)) => rank::module(shell, &agenda, &dt),
        _ => util::placeholder("rank"),
    }
}

fn google_calendars() -> Vec<String> {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Agenda {
        google_calendars: Vec<String>,
    }
    crate::config::section::<Agenda>("agenda").google_calendars
}
