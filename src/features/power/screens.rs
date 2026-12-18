//! Brightness per screen: the laptop panel through `Backlight`, an external monitor
//! over DDC/CI with ddcutil (it has no sysfs backlight).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

use super::Backlight;
use crate::app::Shell;

/// Never all the way off: a black screen looks like a hang.
const MIN_PCT: i32 = 1;

pub trait Screen {
    fn percent(&self) -> i32;
    /// Sets the brightness and returns the percent set.
    fn set_percent(&self, pct: i32) -> i32;
}

impl Screen for Backlight {
    fn percent(&self) -> i32 {
        Backlight::percent(self)
    }

    fn set_percent(&self, pct: i32) -> i32 {
        Backlight::set_percent(self, pct)
    }
}

/// An external monitor on I²C bus `bus`. ddcutil takes a moment per call, so the value
/// is cached, writes run one at a time and only the latest request waits its turn.
struct Ddc {
    bus: String,
    percent: Cell<i32>,
    max: Cell<u32>,
    /// A ddcutil call is running; requests wait in `want`.
    busy: Cell<bool>,
    want: Cell<Option<i32>>,
}

impl Ddc {
    fn new(bus: u32) -> Rc<Self> {
        let ddc = Rc::new(Self {
            bus: bus.to_string(),
            percent: Cell::new(50),
            max: Cell::new(100),
            busy: Cell::new(true),
            want: Cell::new(None),
        });
        ddc.read();
        ddc
    }

    fn run(&self, args: &[&str], flags: gio::SubprocessFlags) -> Option<gio::Subprocess> {
        let mut argv = vec!["ddcutil", "--bus", self.bus.as_str()];
        argv.extend_from_slice(args);
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        gio::Subprocess::newv(&argv, flags | gio::SubprocessFlags::STDERR_SILENCE)
            .map_err(|e| log::warn!("brightness: ddcutil: {e}"))
            .ok()
    }

    /// The monitor's own value, "VCP 10 C <current> <max>".
    fn read(self: &Rc<Self>) {
        let Some(proc) = self.run(&["getvcp", "10", "--brief"], gio::SubprocessFlags::STDOUT_PIPE) else {
            self.busy.set(false);
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Ok((Some(out), _)) = proc.communicate_utf8_future(None::<String>).await {
                let f: Vec<&str> = out.split_whitespace().collect();
                if let (Some(value), Some(max)) = (f.get(3).and_then(|v| v.parse::<u32>().ok()), f.get(4).and_then(|m| m.parse::<u32>().ok()))
                    && max > 0
                {
                    this.max.set(max);
                    this.percent.set((value as f64 * 100.0 / max as f64).round() as i32);
                }
            }
            this.pump();
        });
    }

    /// Writes the waiting request, if any, and then looks again.
    fn pump(self: &Rc<Self>) {
        let Some(pct) = self.want.take() else {
            self.busy.set(false);
            return;
        };
        let raw = (pct as f64 / 100.0 * self.max.get() as f64).round() as u32;
        let Some(proc) = self.run(&["--noverify", "setvcp", "10", &raw.to_string()], gio::SubprocessFlags::STDOUT_SILENCE) else {
            self.busy.set(false);
            return;
        };
        self.busy.set(true);
        let this = self.clone();
        glib::spawn_future_local(async move {
            let _ = proc.wait_future().await;
            this.pump();
        });
    }
}

impl Screen for Rc<Ddc> {
    fn percent(&self) -> i32 {
        self.percent.get()
    }

    fn set_percent(&self, pct: i32) -> i32 {
        let pct = pct.clamp(MIN_PCT, 100);
        self.percent.set(pct);
        self.want.set(Some(pct));
        if !self.busy.get() {
            self.pump();
        }
        pct
    }
}

/// Every screen's brightness, by the connector the bar of that screen knows.
pub struct Screens {
    panel: Option<Rc<Backlight>>,
    external: RefCell<HashMap<String, (u32, Rc<Ddc>)>>,
    /// Connector -> bus as `ddcutil detect` found them, for drivers that give the
    /// connector no `ddc` link (NVIDIA's).
    detected: RefCell<HashMap<String, u32>>,
    detecting: Cell<bool>,
    /// Connectors a detection already ran for, so a monitor without DDC/CI does not
    /// start one on every wheel notch.
    asked: RefCell<Vec<String>>,
}

impl Screens {
    pub fn new(panel: Option<Rc<Backlight>>, display: &gdk::Display) -> Rc<Self> {
        let screens = Rc::new(Self {
            panel,
            external: RefCell::default(),
            detected: RefCell::default(),
            detecting: Cell::new(false),
            asked: RefCell::default(),
        });
        // DDC reads can stall the graphics driver even in a separate
        // process. Start them on connector changes, never on panel map.
        let outputs = display.monitors();
        screens.refresh(&outputs);
        let weak = Rc::downgrade(&screens);
        outputs.connect_items_changed(move |outputs, _, _, _| {
            if let Some(screens) = weak.upgrade() { screens.refresh(outputs); }
        });
        screens
    }

    fn refresh(self: &Rc<Self>, outputs: &gio::ListModel) {
        if crate::util::is_test() { return; }
        let active: Vec<_> = outputs.iter::<gdk::Monitor>().flatten()
            .filter_map(|m| m.connector().map(|s| s.to_string()))
            .collect();
        self.external.borrow_mut().retain(|name, _| active.contains(name));
        self.detected.borrow_mut().retain(|name, _| active.contains(name));
        self.asked.borrow_mut().retain(|name| active.contains(name));
        for name in active {
            if internal(&name) || self.asked.borrow().contains(&name) { continue; }
            self.asked.borrow_mut().push(name.clone());
            let Some(path) = drm_connector(&name) else { continue };
            if let Some(bus) = ddc_bus(&path) {
                self.detected.borrow_mut().insert(name, bus);
            } else {
                self.detect();
            }
        }
        self.read_new();
    }

    fn read_new(&self) {
        let mut external = self.external.borrow_mut();
        for (name, &bus) in self.detected.borrow().iter() {
            if external.get(name).is_none_or(|(prev, _)| *prev != bus) {
                external.insert(name.clone(), (bus, Ddc::new(bus)));
            }
        }
    }

    fn detect(self: &Rc<Self>) {
        if self.detecting.replace(true) {
            return;
        }
        let argv = ["ddcutil", "detect", "--brief"].map(std::ffi::OsStr::new);
        let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
        let proc = match gio::Subprocess::newv(&argv, flags) {
            Ok(proc) => proc,
            Err(e) => {
                log::warn!("brightness: ddcutil: {e}");
                return self.detecting.set(false);
            }
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let reply = proc.communicate_utf8_future(None::<String>).await;
            let Some(screens) = weak.upgrade() else { return };
            screens.detecting.set(false);
            if let Ok((Some(out), _)) = reply {
                let found = parse_detect(&out);
                log::info!("brightness: ddcutil found {found:?}");
                let names = screens.asked.borrow();
                screens.detected.borrow_mut().extend(found.into_iter().filter(|(k, _)| names.contains(k)));
                screens.read_new();
            }
        });
    }

    /// The screen on `connector`; None for a monitor that does not do DDC/CI.
    pub fn for_output(&self, connector: &str) -> Option<Rc<dyn Screen>> {
        if internal(connector) {
            return self.panel.clone().map(|b| b as Rc<dyn Screen>);
        }
        let ddc = self.external.borrow().get(connector)?.1.clone();
        Some(Rc::new(ddc))
    }

    /// The screen of the focused workspace, the laptop panel when that is not known.
    pub fn focused(&self, shell: &Shell) -> Option<Rc<dyn Screen>> {
        let output = {
            let state = shell.niri().state();
            state.workspaces.workspaces.values().find(|w| w.is_focused).and_then(|w| w.output.clone())
        };
        match output {
            Some(output) => self.for_output(&output),
            None => self.panel.clone().map(|b| b as Rc<dyn Screen>),
        }
    }
}

fn internal(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|prefix| name.starts_with(prefix))
}

fn drm_connector(connector: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir("/sys/class/drm").ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let (card, rest) = name.to_str()?.split_once('-')?;
        if !card.starts_with("card") || rest != connector {
            return None;
        }
        Some(entry.path())
    })
}

/// `/sys/class/drm/card1-DP-1/ddc` points at the connector's `i2c-N`.
fn ddc_bus(path: &std::path::Path) -> Option<u32> {
    let target = std::fs::read_link(path.join("ddc")).ok()?;
    target.file_name()?.to_str()?.strip_prefix("i2c-")?.parse().ok()
}

/// `ddcutil detect --brief`: each display block names its "I2C bus: /dev/i2c-N"
/// and then its "DRM connector: cardM-DP-1".
fn parse_detect(out: &str) -> HashMap<String, u32> {
    let mut found = HashMap::new();
    let mut bus = None;
    for line in out.lines().map(str::trim) {
        if let Some(dev) = line.strip_prefix("I2C bus:") {
            bus = dev.trim().strip_prefix("/dev/i2c-").and_then(|n| n.parse::<u32>().ok());
        } else if let Some(drm) = line.strip_prefix("DRM connector:")
            && let (Some(bus), Some((_, connector))) = (bus, drm.trim().split_once('-'))
        {
            found.insert(connector.to_owned(), bus);
        } else if line.is_empty() {
            bus = None;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_output() {
        let out = "Display 1\n   I2C bus:          /dev/i2c-7\n   DRM connector:    card1-DP-1\n   drm_connector_id: 836\n   Monitor:          ACM:Example 30:0000000000001\n\nInvalid display\n   I2C bus:          /dev/i2c-3\n   DRM connector:    card1-HDMI-A-1\n";
        let found = parse_detect(out);
        assert_eq!(found.get("DP-1"), Some(&7));
        assert_eq!(found.get("HDMI-A-1"), Some(&3));
        assert!(parse_detect("No displays found.").is_empty());
    }
}
