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
/// Default schedule when `[night]` is unset in config.toml.
const DEFAULT_TEMP: u32 = 5023;
const FROM: u32 = 19 * 60;
const TO: u32 = 6 * 60 + 30;

#[derive(serde::Deserialize)]
#[serde(default)]
struct NightConfig {
    temperature: u32,
    from: String,
    to: String,
}

impl Default for NightConfig {
    fn default() -> Self {
        Self { temperature: DEFAULT_TEMP, from: "19:00".into(), to: "06:30".into() }
    }
}

thread_local! {
    static NIGHT_CFG_CACHE: Cell<Option<(u64, (u32, u32, u32))>> = const { Cell::new(None) };
}

fn load_cfg() -> (u32, u32, u32) {
    let generation = crate::config::generation();
    if let Some((cached_gen, values)) = NIGHT_CFG_CACHE.with(Cell::get)
        && cached_gen == generation
    {
        return values;
    }
    let cfg: NightConfig = crate::config::section("night");
    let temp = cfg.temperature.clamp(2000, 6500);
    let from = parse_hhmm(&cfg.from).unwrap_or(FROM);
    let to = parse_hhmm(&cfg.to).unwrap_or(TO);
    let values = (temp, from, to);
    NIGHT_CFG_CACHE.with(|c| c.set(Some((generation, values))));
    values
}

fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn in_range(min: u32, from: u32, to: u32) -> bool {
    if from <= to { (from..to).contains(&min) } else { !(to..from).contains(&min) }
}

pub fn init(shell: &Shell) {
    // The nested test compositor shares the host's processes: hands off.
    if util::is_test() || glib::find_program_in_path(PROGRAM).is_none() {
        return;
    }
    let last = Rc::new(Cell::new(None::<bool>));
    let s = shell.clone();
    let tick = move || {
        let (_, from, to) = load_cfg();
        let want = in_range(minutes_now(), from, to);
        // Act only on an edge, so a manual choice survives until the next one.
        if last.replace(Some(want)) != Some(want) {
            let s = s.clone();
            glib::spawn_future_local(async move {
                let is_on = gtk::gio::spawn_blocking(running).await.unwrap_or(false);
                if is_on != want {
                    set(&s, want);
                }
            });
        }
    };
    tick();
    // Ride the shared minute ticker instead of spawning a dedicated 60 s timer.
    if let Some(ticker) = shell.get::<crate::features::agenda::Ticker>() {
        ticker.connect(move |_| {
            tick();
            glib::ControlFlow::Continue
        });
    } else {
        glib::timeout_add_seconds_local(60, move || {
            tick();
            glib::ControlFlow::Continue
        });
    }
}

/// Wires the quick-settings toggle; the returned closure re-reads the state off-thread.
pub fn toggle(t: Rc<Toggle>, shell: &Shell) -> Rc<dyn Fn()> {
    let available = glib::find_program_in_path(PROGRAM).is_some();
    let weak = Rc::downgrade(&t);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let Some(t) = weak.upgrade() else { return };
        if !available {
            t.button.set_sensitive(false);
            return t.set(false, t!("No hyprsunset"));
        }
        let weak = Rc::downgrade(&t);
        glib::spawn_future_local(async move {
            let on = gtk::gio::spawn_blocking(running).await.unwrap_or(false);
            if let Some(t) = weak.upgrade() {
                let (temp, from, to) = load_cfg();
                let label = if on {
                    format!("{temp} K")
                } else {
                    let clock = |min: u32| format!("{:02}:{:02}", min / 60, min % 60);
                    t!("Auto {}–{}", clock(from), clock(to))
                };
                t.set(on, &label);
            }
        });
    });
    let (s, r, weak) = (shell.clone(), refresh.clone(), Rc::downgrade(&t));
    t.button.connect_clicked(move |_| {
        if available {
            let next = weak.upgrade().is_some_and(|t| !t.button.has_css_class("on"));
            set(&s, next);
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
        let (temp, _, _) = load_cfg();
        shell.spawn(&format!("{PROGRAM} --temperature {temp}"));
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

#[cfg(test)]
fn in_window(min: u32) -> bool {
    in_range(min, FROM, TO)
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
