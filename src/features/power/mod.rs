//! Laptop power: the battery from UPower (bar module, low-battery warnings and the
//! suspend at the end), the power profile from power-profiles-daemon and the
//! backlight through logind, with the OSD.

mod backlight;
mod screens;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

use crate::app::Shell;
use crate::dbus;
use crate::util::{self, Subscribers};
pub use backlight::{Backlight, STEP as BRIGHTNESS_STEP};
pub use screens::Screens;

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const PROFILES_NAME: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
const PROFILES_IFACE: &str = "org.freedesktop.UPower.PowerProfiles";

/// Warning levels, as in the quickshell config: low, critical, suspend.
const LOW: f64 = 20.0;
const CRITICAL: f64 = 5.0;
const SUSPEND: f64 = 3.0;

pub const BATTERY_GLYPH: &str = "電";
pub const PROFILES: [(&str, &str, &str); 3] = [
    ("power-saver", "省", "Power saver"),
    ("balanced", "衡", "Balanced"),
    ("performance", "速", "Performance"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatState {
    pub present: bool,
    pub percent: f64,
    /// UPower: 1 charging, 2 discharging, 3 empty, 4 full, 5/6 pending.
    pub state: u32,
    pub to_empty: i64,
    pub to_full: i64,
    /// Watts, positive either way.
    pub rate: f64,
}

impl BatState {
    pub fn charging(&self) -> bool {
        matches!(self.state, 1 | 4 | 5)
    }

    pub fn discharging(&self) -> bool {
        matches!(self.state, 2 | 3 | 6)
    }

    /// "1 h 25 min left", "40 min to full", "charged".
    pub fn eta(&self) -> String {
        match self.state {
            4 => "charged".into(),
            1 if self.to_full > 0 => format!("{} to full", duration(self.to_full)),
            2 if self.to_empty > 0 => format!("{} left", duration(self.to_empty)),
            1 | 5 => "charging".into(),
            _ => "on battery".into(),
        }
    }
}

pub fn duration(secs: i64) -> String {
    let minutes = (secs + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub struct Power {
    battery: Cell<BatState>,
    battery_changed: Subscribers<BatState>,
    profile: RefCell<String>,
    profiles: RefCell<Option<gio::DBusProxy>>,
    profile_changed: Subscribers<str>,
    /// The deepest warning given since the charger was last plugged in.
    warned: Cell<u8>,
}

impl Power {
    fn new(shell: &Shell) -> Rc<Self> {
        let power = Rc::new(Self {
            battery: Cell::default(),
            battery_changed: Subscribers::default(),
            profile: RefCell::default(),
            profiles: RefCell::default(),
            profile_changed: Subscribers::default(),
            warned: Cell::new(0),
        });
        let (weak, shell) = (Rc::downgrade(&power), shell.clone());
        // upowerd is bus-activated and nothing else asks for it at login, so the battery
        // would never show up if the proxy could not start it.
        dbus::watch_with(gio::BusType::System, gio::DBusProxyFlags::NONE, UPOWER, DISPLAY_DEVICE, "org.freedesktop.UPower.Device", move |p| {
            let Some(power) = weak.upgrade() else { return };
            let round_min = |s: i64| if s > 0 { ((s + 30) / 60) * 60 } else { 0 };
            let state = BatState {
                // Type 2 is a battery; a desktop's display device is type 0.
                present: dbus::bool_prop(p, "IsPresent") && dbus::u32_prop(p, "Type") == 2,
                percent: (dbus::f64_prop(p, "Percentage") * 2.0).round() / 2.0,
                state: dbus::u32_prop(p, "State"),
                to_empty: round_min(dbus::i64_prop(p, "TimeToEmpty")),
                to_full: round_min(dbus::i64_prop(p, "TimeToFull")),
                rate: (dbus::f64_prop(p, "EnergyRate").abs() * 10.0).round() / 10.0,
            };
            if power.battery.replace(state) != state {
                power.warn(&shell, &state);
                power.battery_changed.emit(&state);
            }
        });
        let weak = Rc::downgrade(&power);
        dbus::watch(gio::BusType::System, PROFILES_NAME, PROFILES_PATH, PROFILES_IFACE, move |p| {
            let Some(power) = weak.upgrade() else { return };
            power.profiles.replace(Some(p.clone()));
            let active = dbus::str_prop(p, "ActiveProfile");
            if *power.profile.borrow() != active {
                power.profile.replace(active.clone());
                power.profile_changed.emit(&active);
            }
        });
        power
    }

    pub fn battery(&self) -> BatState {
        self.battery.get()
    }

    pub fn connect_battery(&self, f: impl Fn(&BatState) -> glib::ControlFlow + 'static) {
        self.battery_changed.add(f);
    }

    pub fn profile(&self) -> String {
        self.profile.borrow().clone()
    }

    pub fn has_profiles(&self) -> bool {
        self.profiles.borrow().is_some()
    }

    pub fn connect_profile(&self, f: impl Fn(&str) -> glib::ControlFlow + 'static) {
        self.profile_changed.add(f);
    }

    pub fn set_profile(&self, name: &str) -> Result<(), String> {
        if !PROFILES.iter().any(|(id, ..)| *id == name) {
            return Err(format!("unknown profile `{name}`"));
        }
        let proxy = self.profiles.borrow().clone().ok_or("power-profiles-daemon is not running")?;
        dbus::set_prop(&proxy, "ActiveProfile", name.to_variant());
        Ok(())
    }

    /// The next profile in saver → balanced → performance order, wrapping around.
    pub fn cycle_profile(&self) -> Result<String, String> {
        let current = self.profile();
        let at = PROFILES.iter().position(|(id, ..)| *id == current).unwrap_or(0);
        let next = PROFILES[(at + 1) % PROFILES.len()].0;
        self.set_profile(next)?;
        Ok(next.to_owned())
    }

    fn warn(&self, shell: &Shell, state: &BatState) {
        if !state.present || !state.discharging() {
            self.warned.set(0);
            return;
        }
        let level = match state.percent {
            p if p <= SUSPEND => 3,
            p if p <= CRITICAL => 2,
            p if p <= LOW => 1,
            _ => 0,
        };
        if level <= self.warned.get() {
            return;
        }
        self.warned.set(level);
        let pct = state.percent.round();
        match level {
            1 => shell.notify("Battery low", &format!("{pct}% · {}", state.eta())),
            2 => shell.notify_critical("Battery critically low", &format!("{pct}% · plug in the charger")),
            _ => {
                shell.notify_critical("Battery empty", &format!("{pct}% · going to sleep"));
                if util::is_test() {
                    log::info!("test mode: battery at {pct}%, would suspend");
                    return;
                }
                log::warn!("battery at {pct}%: suspending");
                dbus::call_system(
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                    "Suspend",
                    (false,).to_variant(),
                );
            }
        }
    }
}

pub fn init(shell: &Shell) {
    let power = Power::new(shell);
    shell.provide(power.clone());
    let backlight = Backlight::new();
    if let Some(backlight) = &backlight {
        shell.provide(backlight.clone());
    }
    shell.provide(Screens::new(backlight.clone(), shell.display()));
    shell.register_command("battery", "battery state", |shell, _| {
        let power = shell.get::<Power>().ok_or("power service is missing")?;
        let b = power.battery();
        if !b.present {
            return Ok("no battery".into());
        }
        Ok(format!("{:.0}% · {} · {:.1} W", b.percent, b.eta(), b.rate))
    });
    shell.register_command(
        "profile",
        "[next|power-saver|balanced|performance]  power profile",
        |shell, args| {
            let power = shell.get::<Power>().ok_or("power service is missing")?;
            match args {
                [] => Ok(power.profile()),
                [verb] if verb == "next" => {
                    let next = power.cycle_profile()?;
                    show_profile(shell, &next);
                    Ok(next)
                }
                [name] => {
                    power.set_profile(name)?;
                    show_profile(shell, name);
                    Ok(name.clone())
                }
                _ => Err("usage: profile [next|<name>]".into()),
            }
        },
    );
    shell.register_command("brightness", "[+N|-N|N|up|down]  brightness of the focused screen, percent", |shell, args| {
        let screens = shell.get::<Screens>().ok_or("no backlight on this machine")?;
        let screen = screens.focused(shell).ok_or("the focused screen has no brightness control")?;
        let pct = match args {
            [] => return Ok(format!("{}%", screen.percent())),
            [arg] => backlight::parse(arg, screen.percent())?,
            _ => return Err("usage: brightness [+N|-N|N|up|down]".into()),
        };
        let now = screen.set_percent(pct);
        shell.osd().show("光", &t!("Brightness  {}%", now), Some(now as f64 / 100.0));
        Ok(format!("{now}%"))
    });
}

fn show_profile(shell: &Shell, id: &str) {
    if let Some((_, glyph, name)) = PROFILES.iter().find(|(p, ..)| *p == id) {
        shell.osd().show(glyph, name, None);
    }
}

/// Battery in the bar: "電 82%", a mark while charging, red when low. A press opens
/// the quick settings; the wheel moves the backlight.
pub fn battery(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    battery_module(shell, false)
}

pub(super) fn battery_module(shell: &Shell, symbolic: bool) -> gtk::Widget {
    let Some(power) = shell.get::<Power>() else {
        return util::placeholder("battery");
    };
    let glyph = if symbolic {
        util::icon("battery_full")
    } else {
        gtk::Label::builder().label(BATTERY_GLYPH).css_classes(["bat-glyph", "display"]).build()
    };
    let level = gtk::Label::builder().css_classes(["bat-percent", "pixel"]).build();
    let root = gtk::Box::builder().css_classes(["module", "battery"]).visible(false).build();
    root.append(&glyph);
    root.append(&level);

    shell.anchor_panel("energy", &root);
    let s = shell.clone();
    util::on_press(&root, move || {
        if let Err(e) = s.toggle_panel("energy") {
            log::warn!("battery: {e}");
        }
    });
    if let Some(backlight) = shell.get::<Backlight>() {
        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        let s = shell.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let step = (-dy).round() as i32 * backlight::STEP;
            if step != 0 {
                let now = backlight.set_percent(backlight.percent() + step);
                s.osd().show("光", &t!("Brightness  {}%", now), Some(now as f64 / 100.0));
            }
            glib::Propagation::Stop
        });
        root.add_controller(scroll);
    }

    let render = {
        let (root, level) = (root.downgrade(), level.downgrade());
        move |b: &BatState| {
            let (Some(root), Some(level)) = (root.upgrade(), level.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            if root.is_visible() != b.present {
                root.set_visible(b.present);
            }
            if symbolic {
                let text = if b.charging() { "battery_charging_full".into() }
                    else if b.percent >= 98. { "battery_full".into() }
                    else { format!("battery_{}_bar", (b.percent.clamp(0., 100.) * 0.07) as u8) };
                if glyph.label() != text {
                    glyph.set_label(&text);
                }
            }
            let mark = if b.charging() && !symbolic { "+" } else { "" };
            let pct_label = format!("{:.0}%{mark}", b.percent);
            if level.label() != pct_label {
                level.set_label(&pct_label);
            }
            set_class(&root, "urgent", b.discharging() && b.percent <= LOW);
            set_class(&root, "charging", b.charging());
            let tip = t!("Battery {}% · {}\n{} W", format!("{:.0}", b.percent), b.eta(), format!("{:.1}", b.rate));
            if root.tooltip_text().as_deref() != Some(tip.as_str()) {
                root.set_tooltip_text(Some(&tip));
            }
            glib::ControlFlow::Continue
        }
    };
    render(&power.battery());
    power.connect_battery(render);
    root.upcast()
}

pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration(59), "1 min");
        assert_eq!(duration(3600), "1 h");
        assert_eq!(duration(5100), "1 h 25 min");
    }

    #[test]
    fn eta_follows_state() {
        let b = BatState { present: true, percent: 50.0, state: 2, to_empty: 3600, ..Default::default() };
        assert_eq!(b.eta(), "1 h left");
        assert_eq!(BatState { state: 4, ..b }.eta(), "charged");
    }
}
