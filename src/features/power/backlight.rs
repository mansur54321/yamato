//! Screen backlight: read from sysfs, written through logind's
//! `Session.SetBrightness`, which needs no root and no udev rule.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;

use crate::dbus;

/// Percent per key press or wheel notch.
pub const STEP: i32 = 5;
/// Never all the way off: a black screen looks like a hang.
const MIN_PCT: i32 = 1;
const FRESH: Duration = Duration::from_millis(600);

pub struct Backlight {
    dir: PathBuf,
    name: String,
    max: u32,
    /// Last value written and when; sysfs lags behind logind for a moment, so
    /// quick presses step from what was asked, not from a stale reading.
    pending: Cell<Option<(u32, Instant)>>,
    session: Rc<RefCell<Option<String>>>,
}

impl Backlight {
    /// The first device under /sys/class/backlight, if any.
    pub fn new() -> Option<Rc<Self>> {
        let entry = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?;
        let dir = entry.path();
        let max = read_u32(&dir.join("max_brightness")).filter(|&m| m > 0)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        Some(Rc::new(Self { dir, name, max, pending: Cell::new(None), session: Rc::default() }))
    }

    fn raw(&self) -> u32 {
        match self.pending.get() {
            Some((raw, at)) if at.elapsed() < FRESH => raw,
            _ => read_u32(&self.dir.join("brightness")).unwrap_or(self.max),
        }
    }

    pub fn percent(&self) -> i32 {
        let raw = self.raw();
        (raw as f64 * 100.0 / self.max as f64).round() as i32
    }

    /// Sets the backlight and returns the percent actually set.
    pub fn set_percent(&self, pct: i32) -> i32 {
        let pct = pct.clamp(MIN_PCT, 100);
        let raw = ((pct as f64 / 100.0 * self.max as f64).round() as u32).clamp(1, self.max);
        self.pending.set(Some((raw, Instant::now())));
        let args = ("backlight", self.name.as_str(), raw).to_variant();
        if let Some(session) = self.session.borrow().as_deref() {
            set_brightness(session, args);
            return pct;
        }
        // yamato.service is not inside the login session, so `session/auto` would
        // not resolve: ask logind for the user's graphical session once.
        let session = self.session.clone();
        dbus::get_system(
            "org.freedesktop.login1",
            "/org/freedesktop/login1/user/self",
            "org.freedesktop.login1.User",
            "Display",
            move |value| {
                let Some((_, path)) = value.get::<(String, gtk::glib::variant::ObjectPath)>() else {
                    return log::warn!("backlight: no graphical session");
                };
                let path = path.as_str().to_owned();
                set_brightness(&path, args);
                session.replace(Some(path));
            },
        );
        pct
    }
}

fn set_brightness(session: &str, args: gtk::glib::Variant) {
    dbus::call_system("org.freedesktop.login1", session, "org.freedesktop.login1.Session", "SetBrightness", args);
}

fn read_u32(path: &std::path::Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// `+N`, `-N`, `N`, `up`, `down` against the current percent.
pub fn parse(arg: &str, current: i32) -> Result<i32, String> {
    let number = arg.strip_suffix('%').unwrap_or(arg);
    let num = |s: &str| s.parse::<i32>().map_err(|_| format!("expected +N, -N, N, up or down, got `{arg}`"));
    Ok(match number {
        "up" => current + STEP,
        "down" => current - STEP,
        n if n.starts_with('+') => current + num(&n[1..])?,
        n if n.starts_with('-') => current - num(&n[1..])?,
        n => num(n)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps() {
        assert_eq!(parse("up", 40), Ok(45));
        assert_eq!(parse("-10", 40), Ok(30));
        assert_eq!(parse("70%", 40), Ok(70));
        assert!(parse("x", 40).is_err());
    }
}
