//! Night light through hyprsunset: on from 19:00 to 06:30, like quickshell ii.
//! A manual toggle holds until the next edge of that window.

use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::time::Duration;

use chrono::Timelike;
use gtk::{glib, prelude::*};

use super::Toggle;
use crate::app::Shell;
use crate::util;

const PROGRAM: &str = "hyprsunset";
const TEMPERATURE: &str = "5023";
/// Minutes after midnight.
const FROM: u32 = 19 * 60;
const TO: u32 = 6 * 60 + 30;

pub fn init(shell: &Shell) {
    // The nested test compositor shares the host's processes: hands off.
    if util::is_test() || glib::find_program_in_path(PROGRAM).is_none() {
        return;
    }
    let last = Rc::new(Cell::new(None::<bool>));
    let s = shell.clone();
    let tick = move || {
        let want = in_window(minutes_now());
        // Act only on an edge, so a manual choice survives until the next one.
        if last.replace(Some(want)) != Some(want) && running() != want {
            set(&s, want);
        }
    };
    tick();
    glib::timeout_add_seconds_local(60, move || {
        tick();
        glib::ControlFlow::Continue
    });
}

/// Wires the quick-settings toggle; the returned closure re-reads the state.
pub fn toggle(t: Rc<Toggle>, shell: &Shell) -> Rc<dyn Fn()> {
    let available = glib::find_program_in_path(PROGRAM).is_some();
    let weak = Rc::downgrade(&t);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let Some(t) = weak.upgrade() else { return };
        if !available {
            return t.set(false, "no hyprsunset");
        }
        let on = running();
        t.set(on, if on { "5023 K" } else { "auto 19–06:30" });
    });
    let (s, r) = (shell.clone(), refresh.clone());
    t.button.connect_clicked(move |_| {
        if available {
            set(&s, !running());
            // hyprsunset needs a moment to start or exit.
            let r = r.clone();
            glib::timeout_add_local_once(Duration::from_millis(300), move || r());
        }
    });
    refresh
}

pub(crate) fn set(shell: &Shell, on: bool) {
    if util::is_test() {
        return log::info!("night light: test mode, not switching to {on}");
    }
    if on {
        shell.spawn(&format!("{PROGRAM} --temperature {TEMPERATURE}"));
    } else {
        shell.spawn(&format!("pkill -x {PROGRAM}"));
    }
}

pub(crate) fn running() -> bool {
    let Ok(dir) = fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == PROGRAM)
    })
}

fn minutes_now() -> u32 {
    let now = chrono::Local::now();
    now.hour() * 60 + now.minute()
}

fn in_window(min: u32) -> bool {
    min >= FROM || min < TO
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_wraps_midnight() {
        assert!(super::in_window(19 * 60));
        assert!(super::in_window(2 * 60));
        assert!(!super::in_window(6 * 60 + 30));
        assert!(!super::in_window(12 * 60));
    }
}
