//! ii's VpnIndicator.qml: the wifi-vpn helper's state as a key pill, and a popup
//! to pick a profile or switch the VPN on and off. Without the helper the pill
//! stays in its neutral "unknown" look.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};

use gtk::{gio, glib, prelude::*};
use serde::Deserialize;

use crate::app::Shell;
use crate::features::network::{self, Network};
use crate::util::{self, Subscribers};

const STATUS: &str = "/usr/local/libexec/wifi-vpn/status.py";
const POWER_OFF: &str = "/usr/local/bin/wifi-vpn-power-off";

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

struct VpnStore {
    status: RefCell<Option<VpnStatus>>,
    busy: Cell<bool>,
    polling: Cell<bool>,
    poll_pending: Cell<bool>,
    error: RefCell<String>,
    changed: Subscribers<()>,
}

thread_local! {
    static STORE: RefCell<Weak<VpnStore>> = const { RefCell::new(Weak::new()) };
}

impl VpnStore {
    fn shared(shell: &Shell) -> Rc<Self> {
        STORE.with(|slot| {
            if let Some(store) = slot.borrow().upgrade() {
                return store;
            }
            let store = Rc::new(Self {
                status: RefCell::new(None),
                busy: Cell::new(false),
                polling: Cell::new(false),
                poll_pending: Cell::new(false),
                error: RefCell::default(),
                changed: Subscribers::default(),
            });
            *slot.borrow_mut() = Rc::downgrade(&store);
            if let Some(net) = shell.get::<Network>() {
                let weak = Rc::downgrade(&store);
                let last_sig = RefCell::new(None);
                net.subscribe(move |state| {
                    let Some(store) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let sig = network::net_vpn_sig(state);
                    if last_sig.borrow().as_ref() != Some(&sig) {
                        last_sig.replace(Some(sig));
                        store.poll();
                    }
                    glib::ControlFlow::Continue
                });
            } else {
                store.poll();
            }
            store
        })
    }

    fn known(&self) -> Option<bool> {
        self.status.borrow().as_ref().filter(|s| s.available).map(|s| s.active)
    }

    fn poll(self: &Rc<Self>) {
        if self.polling.replace(true) {
            self.poll_pending.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        run(&[STATUS], move |ok, out| {
            let Some(store) = weak.upgrade() else { return };
            store.polling.set(false);
            let status = if ok { serde_json::from_str::<VpnStatus>(&out).ok() } else { None };
            if *store.status.borrow() != status {
                store.status.replace(status);
                store.changed.emit(&());
            }
            if store.poll_pending.replace(false) {
                store.poll();
            }
        });
    }

    fn act(self: &Rc<Self>, argv: &[&str], failure: &'static str) {
        self.busy.set(true);
        self.error.replace(String::new());
        self.changed.emit(&());
        let weak = Rc::downgrade(self);
        run(argv, move |ok, _| {
            let Some(store) = weak.upgrade() else { return };
            store.busy.set(false);
            if !ok {
                store.error.replace(failure.into());
            }
            store.changed.emit(&());
            store.poll();
        });
    }
}

struct Vpn {
    store: Rc<VpnStore>,
    button: glib::WeakRef<gtk::Button>,
    body: glib::WeakRef<gtk::Box>,
}

pub fn vpn(shell: &Shell) -> gtk::Widget {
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
    let popover = super::popup(&button, &body);
    let store = VpnStore::shared(shell);
    let vpn = Rc::new(Vpn {
        store: store.clone(),
        button: button.downgrade(),
        body: body.downgrade(),
    });
    let (v, p_open) = (vpn.clone(), popover.clone());
    button.connect_clicked(move |_| {
        v.store.poll();
        v.rebuild();
        p_open.popup();
    });
    let b_clear = body.downgrade();
    popover.connect_closed(move |_| {
        if let Some(body) = b_clear.upgrade() {
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
        }
    });
    vpn.apply();

    let weak = Rc::downgrade(&vpn);
    store.changed.add(move |_| {
        let Some(vpn) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if vpn.button.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        vpn.apply();
        glib::ControlFlow::Continue
    });
    button.upcast()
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
    fn apply(self: &Rc<Self>) {
        let Some(button) = self.button.upgrade() else { return };
        let known = self.store.known();
        for (class, on) in [("active", known == Some(true)), ("inactive", known == Some(false))] {
            if on { button.add_css_class(class) } else { button.remove_css_class(class) }
        }
        if let Some(strike) = button.child().and_downcast::<gtk::Overlay>().and_then(|o| o.last_child()) {
            strike.set_visible(known == Some(false));
        }
        if self.body.upgrade().is_some_and(|b| b.is_mapped()) {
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
        let status = self.store.status.borrow().clone();
        let busy = self.store.busy.get();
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
        let error = self.store.error.borrow().clone();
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
            let s = Rc::downgrade(&self.store);
            let id = profile.id.clone();
            button.connect_clicked(move |_| {
                if let Some(s) = s.upgrade() {
                    let unit = format!("wifi-vpn-select@{id}.service");
                    s.act(&["systemctl", "start", &unit], "Could not switch the profile. Try again.");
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
        let s = Rc::downgrade(&self.store);
        let active = status.active;
        power.connect_clicked(move |_| {
            if let Some(s) = s.upgrade() {
                if active {
                    s.act(&[POWER_OFF], "VPN still on: cancelled or the password was not confirmed.");
                } else {
                    s.act(&["systemctl", "start", "wifi-vpn-power@on.service"], "Could not turn VPN on. Try again.");
                }
            }
        });
        body.append(&power);
    }
}
