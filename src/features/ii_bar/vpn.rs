//! ii's VpnIndicator.qml: the wifi-vpn helper's state as a key pill, and a popup
//! to pick a profile or switch the VPN on and off. Without the helper the pill
//! stays in its neutral "unknown" look.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib, prelude::*};
use serde::Deserialize;

use crate::util;

const STATUS: &str = "/usr/local/libexec/wifi-vpn/status.py";
const POWER_OFF: &str = "/usr/local/bin/wifi-vpn-power-off";
const PERIOD: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct VpnStatus {
    available: bool,
    active: bool,
    connection_available: bool,
    profiles: Vec<Profile>,
    selected_id: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Profile {
    id: String,
    name: String,
}

struct Vpn {
    button: glib::WeakRef<gtk::Button>,
    body: glib::WeakRef<gtk::Box>,
    status: RefCell<Option<VpnStatus>>,
    busy: RefCell<bool>,
    polling: std::cell::Cell<bool>,
    error: RefCell<String>,
}

pub fn vpn() -> gtk::Widget {
    let strike = gtk::Box::builder()
        .css_classes(["ii-vpn-strike"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    strike.append(&gtk::Box::builder().css_classes(["line"]).hexpand(true).valign(gtk::Align::Center).build());
    let content = gtk::Overlay::builder().child(&util::icon("vpn_key")).build();
    content.add_overlay(&strike);
    let button = gtk::Button::builder()
        .css_classes(["ii-vpn"])
        .child(&content)
        .valign(gtk::Align::Center)
        .tooltip_text("VPN")
        .build();

    if !Path::new(STATUS).exists() {
        button.set_visible(false);
        return button.upcast();
    }

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(260).build();
    let popover = gtk::Popover::builder().css_classes(["ii-popup"]).child(&body).has_arrow(false).build();
    popover.set_parent(&button);
    let vpn = Rc::new(Vpn {
        button: button.downgrade(),
        body: body.downgrade(),
        status: RefCell::new(None),
        busy: RefCell::new(false),
        polling: std::cell::Cell::new(false),
        error: RefCell::default(),
    });
    let v = vpn.clone();
    button.connect_clicked(move |_| {
        v.rebuild();
        popover.popup();
    });
    vpn.apply(true);

    let weak = Rc::downgrade(&vpn);
    poll(&weak);
    glib::timeout_add_local(PERIOD, move || {
        let Some(vpn) = weak.upgrade() else { return glib::ControlFlow::Break };
        if vpn.button.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        poll(&weak);
        glib::ControlFlow::Continue
    });
    button.upcast()
}

fn poll(weak: &std::rc::Weak<Vpn>) {
    let Some(vpn) = weak.upgrade() else { return };
    if vpn.polling.replace(true) {
        return;
    }
    let weak = weak.clone();
    run(&[STATUS], move |ok, out| {
        let Some(vpn) = weak.upgrade() else { return };
        vpn.polling.set(false);
        let status = if ok { serde_json::from_str::<VpnStatus>(&out).ok() } else { None };
        let changed = *vpn.status.borrow() != status;
        vpn.status.replace(status);
        vpn.apply(changed);
    });
}

/// Runs `argv` and hands over whether it succeeded and its stdout.
fn run(argv: &[&str], done: impl FnOnce(bool, String) + 'static) {
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let proc = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) {
        Ok(p) => p,
        Err(e) => {
            log::debug!("vpn: {e}");
            return done(false, String::new());
        }
    };
    proc.clone().communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        let out = result.ok().and_then(|(out, _)| out).map(|s| s.to_string()).unwrap_or_default();
        done(proc.is_successful(), out);
    });
}

impl Vpn {
    /// Known: the helper answered and reports a usable VPN.
    fn known(&self) -> Option<bool> {
        self.status.borrow().as_ref().filter(|s| s.available).map(|s| s.active)
    }

    fn apply(self: &Rc<Self>, changed: bool) {
        let Some(button) = self.button.upgrade() else { return };
        let known = self.known();
        for (class, on) in [("active", known == Some(true)), ("inactive", known == Some(false))] {
            if on { button.add_css_class(class) } else { button.remove_css_class(class) }
        }
        if let Some(strike) = button.child().and_downcast::<gtk::Overlay>().and_then(|o| o.last_child()) {
            strike.set_visible(known == Some(false));
        }
        if changed && self.body.upgrade().is_some_and(|b| b.is_mapped()) {
            self.rebuild();
        }
    }

    fn rebuild(self: &Rc<Self>) {
        let Some(body) = self.body.upgrade() else { return };
        while let Some(child) = body.first_child() {
            body.remove(&child);
        }
        let header = gtk::Box::builder().spacing(8).css_classes(["ii-popup-header"]).build();
        header.append(&util::icon("vpn_key"));
        header.append(&gtk::Label::new(Some("VPN")));
        body.append(&header);

        let note = |text: &str, class: &str| {
            let label = gtk::Label::builder().label(text).wrap(true).xalign(0.0).css_classes([class]).build();
            body.append(&label);
        };
        let status = self.status.borrow().clone();
        let busy = *self.busy.borrow();
        if busy {
            note("Applying VPN settings…", "dim");
        }
        let Some(status) = status.filter(|s| s.available) else {
            if !busy {
                note("VPN status unavailable", "dim");
            }
            return;
        };
        if !status.connection_available {
            note("Connect to Wi-Fi or a wired network", "dim");
        }
        let error = self.error.borrow().clone();
        if !error.is_empty() {
            note(&error, "ii-error");
        }
        if status.profiles.is_empty() {
            note("No saved profiles", "dim");
        }
        for profile in &status.profiles {
            let row = gtk::Box::builder().spacing(8).build();
            row.append(&gtk::Label::builder().label(&profile.name).hexpand(true).xalign(0.0).build());
            let selected = profile.id == status.selected_id;
            if selected {
                row.append(&util::icon("check"));
            }
            let button = gtk::Button::builder().child(&row).css_classes(["ii-vpn-profile"]).sensitive(!busy).build();
            if selected {
                button.add_css_class("selected");
            }
            let v = Rc::downgrade(self);
            let id = profile.id.clone();
            button.connect_clicked(move |_| {
                if let Some(v) = v.upgrade() {
                    let unit = format!("wifi-vpn-select@{id}.service");
                    v.act(&["systemctl", "start", &unit], "Could not switch the profile. Try again.");
                }
            });
            body.append(&button);
        }
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let (label, icon) = if status.active { ("Turn VPN off (password)", "power_settings_new") } else { ("Turn VPN on", "power_settings_new") };
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&util::icon(icon));
        row.append(&gtk::Label::new(Some(label)));
        let power = gtk::Button::builder().child(&row).css_classes(["ii-vpn-profile"]).sensitive(!busy).build();
        let v = Rc::downgrade(self);
        let active = status.active;
        power.connect_clicked(move |_| {
            if let Some(v) = v.upgrade() {
                if active {
                    v.act(&[POWER_OFF], "VPN still on: cancelled or the password was not confirmed.");
                } else {
                    v.act(&["systemctl", "start", "wifi-vpn-power@on.service"], "Could not turn VPN on. Try again.");
                }
            }
        });
        body.append(&power);
    }

    fn act(self: &Rc<Self>, argv: &[&str], failure: &'static str) {
        self.busy.replace(true);
        self.error.replace(String::new());
        self.rebuild();
        let weak = Rc::downgrade(self);
        run(argv, move |ok, _| {
            let Some(vpn) = weak.upgrade() else { return };
            vpn.busy.replace(false);
            if !ok {
                vpn.error.replace(failure.into());
            }
            poll(&weak);
            vpn.rebuild();
        });
    }
}
