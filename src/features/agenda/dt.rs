//! Devil Trigger, a focus timer: do-not-disturb goes on, the rank module counts
//! down, and when time is up (or on `dt off`) the previous DND state comes back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;

use super::dates;
use super::flash::{self, Tone};
use crate::app::Shell;
use crate::util::{self, Subscribers};

const DEFAULT_MINUTES: f64 = 25.0;
const MAX_MINUTES: f64 = 24.0 * 60.0;
const USAGE: &str = "dt [on|off|toggle] [minutes]";
/// 魔, "demon": the Devil Trigger glyph.
pub const DT_GLYPH: &str = "魔";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Status,
    On(f64),
    Off,
    Toggle(f64),
}

/// `dt`, `dt on [min]`, `dt off`, `dt toggle [min]`; minutes may be fractional.
pub fn parse(args: &[String]) -> Result<Action, String> {
    let minutes = |arg: Option<&String>| match arg {
        None => Ok(DEFAULT_MINUTES),
        Some(text) => text
            .parse::<f64>()
            .ok()
            .filter(|m| m.is_finite() && *m > 0.0 && *m <= MAX_MINUTES)
            .ok_or_else(|| format!("minutes must be a number above 0 and at most {MAX_MINUTES}, got `{text}`")),
    };
    let usage = || format!("usage: {USAGE}");
    match args {
        [] => Ok(Action::Status),
        [verb, rest @ ..] if rest.len() <= 1 => match verb.as_str() {
            "on" => Ok(Action::On(minutes(rest.first())?)),
            "toggle" => Ok(Action::Toggle(minutes(rest.first())?)),
            "off" if rest.is_empty() => Ok(Action::Off),
            _ => Err(usage()),
        },
        _ => Err(usage()),
    }
}

pub struct DevilTrigger {
    shell: Shell,
    until: Cell<Option<Instant>>,
    /// DND as it was before Devil Trigger, restored at the end.
    prev_dnd: Cell<Option<bool>>,
    tick: RefCell<Option<glib::SourceId>>,
    changed: Subscribers<()>,
}

impl DevilTrigger {
    pub fn new(shell: &Shell) -> Rc<Self> {
        Rc::new(Self {
            shell: shell.clone(),
            until: Cell::new(None),
            prev_dnd: Cell::new(None),
            tick: RefCell::new(None),
            changed: Subscribers::default(),
        })
    }

    /// Whole seconds left, rounded up; `None` while off.
    pub fn seconds_left(&self) -> Option<u64> {
        let left = self.until.get()?.saturating_duration_since(Instant::now());
        Some(left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }

    pub fn connect_changed(&self, f: impl Fn() -> glib::ControlFlow + 'static) {
        self.changed.add(move |_| f());
    }

    pub fn status(&self) -> String {
        match self.seconds_left() {
            Some(left) => format!("on {}", dates::countdown(left)),
            None => "off".into(),
        }
    }

    pub fn run(self: &Rc<Self>, action: Action) -> String {
        match action {
            Action::Status => {}
            Action::On(minutes) => self.start(minutes),
            Action::Off => self.stop(false),
            Action::Toggle(minutes) => {
                if self.until.get().is_some() {
                    self.stop(false);
                } else {
                    self.start(minutes);
                }
            }
        }
        self.status()
    }

    fn start(self: &Rc<Self>, minutes: f64) {
        if self.prev_dnd.get().is_none() {
            self.prev_dnd.set(Some(self.shell.dnd()));
        }
        self.shell.set_dnd(true);
        self.until.set(Some(Instant::now() + Duration::from_secs_f64(minutes * 60.0)));
        log::info!("devil trigger: on for {minutes} min");
        flash::show(&self.shell, Tone::Red, None);
        self.schedule();
        self.changed.emit(&());
    }

    fn stop(&self, expired: bool) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        if self.until.take().is_none() {
            return;
        }
        if let Some(prev) = self.prev_dnd.take() {
            self.shell.set_dnd(prev);
        }
        if expired {
            log::info!("devil trigger: time is up");
            // A test on the host bus would pop the notification on the real desktop.
            if util::may_own_bus_names() {
                self.shell.notify("Devil Trigger", "Time's up");
            } else {
                log::info!("devil trigger: test mode on the host bus, notification not sent");
            }
            self.shell.osd().show_toned(DT_GLYPH, "Time's up", "dt");
            flash::show(&self.shell, Tone::Red, None);
        } else {
            log::info!("devil trigger: off");
        }
        self.changed.emit(&());
    }

    /// Wakes when the shown second changes; nothing runs while Devil Trigger is off.
    fn schedule(self: &Rc<Self>) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        let Some(until) = self.until.get() else {
            return;
        };
        let left = until.saturating_duration_since(Instant::now());
        let to_next = match left.subsec_nanos() {
            0 => Duration::from_secs(1),
            nanos => Duration::from_nanos(u64::from(nanos)),
        };
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(to_next + Duration::from_millis(2), move || {
            let Some(dt) = weak.upgrade() else {
                return;
            };
            dt.tick.take();
            if dt.seconds_left() == Some(0) {
                dt.stop(true);
            } else {
                dt.changed.emit(&());
                dt.schedule();
            }
        });
        *self.tick.borrow_mut() = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn commands() {
        assert_eq!(parse(&args(&[])), Ok(Action::Status));
        assert_eq!(parse(&args(&["on"])), Ok(Action::On(25.0)));
        assert_eq!(parse(&args(&["on", "0.1"])), Ok(Action::On(0.1)));
        assert_eq!(parse(&args(&["toggle", "50"])), Ok(Action::Toggle(50.0)));
        assert_eq!(parse(&args(&["off"])), Ok(Action::Off));
        assert!(parse(&args(&["off", "5"])).is_err());
        assert!(parse(&args(&["on", "0"])).is_err());
        assert!(parse(&args(&["on", "-3"])).is_err());
        assert!(parse(&args(&["on", "NaN"])).is_err());
        assert!(parse(&args(&["on", "inf"])).is_err());
        assert!(parse(&args(&["on", "5", "6"])).is_err());
        assert!(parse(&args(&["start"])).is_err());
    }
}
