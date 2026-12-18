//! The Wi-Fi part of the network panel, through nmcli: the radio switch, networks
//! in range (strongest access point per name), connect, disconnect, and a password
//! field for a secured network NetworkManager has no secrets for. Hidden when the
//! machine has no Wi-Fi device. The list is read when the panel opens and after
//! each action; the refresh button asks for a rescan.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{pango, prelude::*};

use crate::features::quick;
use crate::util;

/// Height of the network list before it scrolls (about six rows).
const LIST_MAX_HEIGHT: i32 = 260;
/// The list keeps about four rows even when the panel is taller than the screen
/// and GTK shrinks its scrolled parts.
const LIST_MIN_HEIGHT: i32 = 190;

#[derive(Clone, Debug, PartialEq)]
pub struct Ap {
    pub ssid: String,
    pub signal: u8,
    /// nmcli's SECURITY ("WPA2", "WPA1 WPA2", "WPA3"); empty for an open network.
    pub security: String,
    pub in_use: bool,
}

pub struct Wifi {
    pub root: gtk::Box,
    power: gtk::Switch,
    rescan: gtk::Button,
    scroll: gtk::ScrolledWindow,
    list: gtk::Box,
    note: gtk::Label,
    /// The Wi-Fi interface ("wlan0"); empty when there is none.
    device: RefCell<String>,
    /// SSID whose row shows the password field.
    asking: RefCell<Option<String>>,
    /// SSID being connected or disconnected.
    busy: RefCell<Option<String>>,
    aps: RefCell<Vec<Ap>>,
    scan_gen: std::cell::Cell<u64>,
}

impl Wifi {
    pub fn new() -> Rc<Self> {
        let power = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Wi-Fi").build();
        let rescan = gtk::Button::builder()
            .child(&util::icon("refresh"))
            .css_classes(["icon-button"])
            .focus_on_click(false)
            .tooltip_text(t!("Refresh"))
            .build();
        let title = gtk::Label::builder()
            .label("Wi-Fi")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["section-title"])
            .build();
        let head = gtk::Box::builder().css_classes(["net-wifi-head"]).build();
        head.append(&title);
        head.append(&rescan);
        head.append(&power);

        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["net-wifi-list"])
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(LIST_MAX_HEIGHT)
            .child(&list)
            .build();
        let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["net-conn-detail", "dim"]).build();
        note.set_visible(false);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["panel-section", "net-wifi"])
            .visible(false)
            .build();
        root.append(&head);
        root.append(&scroll);
        root.append(&note);

        let wifi = Rc::new(Self {
            root,
            power,
            rescan,
            scroll: scroll.clone(),
            list,
            note,
            device: RefCell::default(),
            asking: RefCell::new(None),
            busy: RefCell::new(None),
            aps: RefCell::default(),
            scan_gen: std::cell::Cell::new(0),
        });
        let weak = Rc::downgrade(&wifi);
        wifi.power.connect_state_set(move |switch, on| {
            if let Some(wifi) = weak.upgrade()
                && switch.is_sensitive()
                && switch.state() != on
            {
                let w = Rc::downgrade(&wifi);
                quick::run(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }], move |ok, out| {
                    if let Some(wifi) = w.upgrade() {
                        if !ok {
                            wifi.show_note(&format!("Radio: {}", first_line(&out)));
                        }
                        wifi.refresh(false);
                    }
                });
            }
            gtk::glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&wifi);
        wifi.rescan.connect_clicked(move |_| {
            if let Some(wifi) = weak.upgrade() {
                wifi.refresh(true);
            }
        });
        wifi
    }

    /// Finds the Wi-Fi device, the radio state and the networks in range.
    pub fn refresh(self: &Rc<Self>, rescan: bool) {
        if glib_program("nmcli").is_none() {
            return self.root.set_visible(false);
        }
        let generation = self.scan_gen.get().wrapping_add(1);
        self.scan_gen.set(generation);
        if rescan {
            self.rescan.set_sensitive(false);
            self.rescan.set_child(Some(&util::spinner()));
        }
        let weak = Rc::downgrade(self);
        quick::run(&["nmcli", "-t", "-e", "yes", "-f", "DEVICE,TYPE", "device"], move |ok, out| {
            let Some(wifi) = weak.upgrade().filter(|w| w.scan_gen.get() == generation) else { return };
            let device = if ok { wifi_device(&out) } else { None };
            wifi.root.set_visible(device.is_some());
            let Some(device) = device else {
                wifi.finish_scan();
                return;
            };
            wifi.device.replace(device);
            let w = Rc::downgrade(&wifi);
            quick::run(&["nmcli", "-t", "-f", "WIFI", "radio"], move |_, out| {
                let Some(wifi) = w.upgrade().filter(|w| w.scan_gen.get() == generation) else { return };
                let on = out.trim() == "enabled";
                wifi.set_power(on);
                if wifi.rescan.child().is_some_and(|w| w.has_css_class("yamato-busy")) { wifi.rescan.set_sensitive(false); }
                if !on {
                    wifi.finish_scan();
                    wifi.aps.replace(Vec::new());
                    return wifi.render();
                }
                let w = Rc::downgrade(&wifi);
                let device = wifi.device.borrow().clone();
                let argv = [
                    "nmcli", "-t", "-e", "yes", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list",
                    "ifname", &device, "--rescan", if rescan { "yes" } else { "auto" },
                ];
                quick::run(&argv, move |ok, out| {
                    let Some(wifi) = w.upgrade().filter(|w| w.scan_gen.get() == generation) else { return };
                    wifi.finish_scan();
                    if ok {
                        wifi.aps.replace(parse_list(&out));
                    } else {
                        wifi.show_note(&t!("Network scan · {}", first_line(&out)));
                    }
                    wifi.render();
                });
            });
        });
    }

    fn finish_scan(&self) {
        if self.rescan.child().is_some_and(|w| w.has_css_class("yamato-busy")) {
            self.rescan.set_child(Some(&util::icon("refresh")));
        }
        self.rescan.set_sensitive(self.power.is_active());
    }

    pub fn close(&self) {
        self.scan_gen.set(self.scan_gen.get().wrapping_add(1));
        self.finish_scan();
        self.asking.replace(None);
        self.note.set_visible(false);
    }

    fn set_power(&self, on: bool) {
        // Insensitive while following NetworkManager, so the handler does nothing.
        self.power.set_sensitive(false);
        self.power.set_state(on);
        self.power.set_active(on);
        self.power.set_sensitive(true);
        self.rescan.set_sensitive(on);
    }

    fn render(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let aps = self.aps.borrow().clone();
        if self.power.is_active() && aps.is_empty() {
            self.list.append(&gtk::Label::builder().label(t!("No networks nearby")).xalign(0.0).css_classes(["dim"]).build());
        }
        for ap in &aps {
            self.list.append(&self.row(ap));
        }
        self.scroll.set_min_content_height(if aps.len() >= 4 { LIST_MIN_HEIGHT } else { -1 });
    }

    fn row(self: &Rc<Self>, ap: &Ap) -> gtk::Box {
        let busy = self.busy.borrow().as_deref() == Some(ap.ssid.as_str());
        let name = gtk::Label::builder()
            .label(&ap.ssid)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(26)
            .css_classes(["net-wifi-name"])
            .build();
        let detail = gtk::Label::builder().label(detail(ap, busy)).xalign(0.0).css_classes(["net-conn-detail", "dim"]).build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        text.append(&name);
        text.append(&detail);
        let inner = gtk::Box::builder().css_classes(["net-wifi-ap"]).build();
        if busy { inner.append(&util::spinner()); } else { inner.append(&util::icon(signal_icon(ap.signal))); }
        inner.append(&text);
        if !ap.security.is_empty() {
            inner.append(&util::icon("lock"));
        }
        let button = gtk::Button::builder()
            .child(&inner)
            .css_classes(["net-wifi-row"])
            .focus_on_click(false)
            .sensitive(self.busy.borrow().is_none())
            .tooltip_text(if ap.in_use { t!("Disconnect") } else { t!("Connect") })
            .build();
        if ap.in_use {
            button.add_css_class("on");
        }
        let (weak, a) = (Rc::downgrade(self), ap.clone());
        button.connect_clicked(move |_| {
            if let Some(wifi) = weak.upgrade() {
                wifi.act(&a);
            }
        });

        let row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        row.append(&button);
        if self.asking.borrow().as_deref() == Some(ap.ssid.as_str()) {
            let entry = gtk::PasswordEntry::builder()
                .placeholder_text(t!("Password"))
                .show_peek_icon(true)
                .activates_default(false)
                .css_classes(["net-dns-entry", "net-wifi-password"])
                .build();
            let (weak, ssid) = (Rc::downgrade(self), ap.ssid.clone());
            entry.connect_activate(move |entry| {
                let password = entry.text().to_string();
                if let (Some(wifi), false) = (weak.upgrade(), password.is_empty()) {
                    wifi.connect(&ssid, Some(&password));
                }
            });
            row.append(&entry);
            // Once the row is in the list: focus scrolls the field into view.
            gtk::glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        }
        row
    }

    fn act(self: &Rc<Self>, ap: &Ap) {
        if ap.in_use {
            let device = self.device.borrow().clone();
            self.run(&ap.ssid, &["nmcli", "device", "disconnect", &device]);
        } else {
            self.connect(&ap.ssid, None);
        }
    }

    /// Without a password NetworkManager uses the saved profile or an open network.
    /// With one, the password goes through a 0600 file in XDG_RUNTIME_DIR, never
    /// `argv` (anyone can read `/proc/<pid>/cmdline`). nmcli takes such a file only
    /// in `connection up`, not in `device wifi connect`: the network's saved profile
    /// is brought up with it, or one is made first and dropped again if that fails.
    fn connect(self: &Rc<Self>, ssid: &str, password: Option<&str>) {
        let device = self.device.borrow().clone();
        let Some(password) = password else {
            return self.run(ssid, &["nmcli", "device", "wifi", "connect", ssid, "ifname", &device]);
        };
        let security = self.aps.borrow().iter().find(|a| a.ssid == ssid).map(|a| a.security.clone()).unwrap_or_default();
        let Some(key_mgmt) = key_mgmt(&security) else {
            return self.show_note(&format!("{ssid}: {security} networks are not supported here"));
        };
        let path = gtk::glib::user_runtime_dir().join(format!("yamato-wifi-psk-{}", std::process::id()));
        if let Err(e) = crate::util::write_atomic(&path, passwd_file(password).as_bytes()) {
            return self.show_note(&format!("{ssid}: {e}"));
        }
        let file = path.to_string_lossy().into_owned();
        let argv = ["sh", "-c", CONNECT_WITH_FILE, "yamato-wifi", ssid, &device, &file, key_mgmt];
        self.run_with_cleanup(ssid, &argv, Some(path));
    }

    fn run(self: &Rc<Self>, ssid: &str, argv: &[&str]) {
        self.run_with_cleanup(ssid, argv, None);
    }

    fn run_with_cleanup(self: &Rc<Self>, ssid: &str, argv: &[&str], cleanup: Option<std::path::PathBuf>) {
        if self.busy.borrow().is_some() {
            if let Some(path) = cleanup {
                let _ = std::fs::remove_file(path);
            }
            return;
        }
        self.busy.replace(Some(ssid.to_owned()));
        self.note.set_visible(false);
        self.render();
        let (weak, ssid) = (Rc::downgrade(self), ssid.to_owned());
        quick::run(argv, move |ok, out| {
            if let Some(path) = cleanup {
                let _ = std::fs::remove_file(path);
            }
            let Some(wifi) = weak.upgrade() else { return };
            wifi.busy.replace(None);
            if ok {
                wifi.asking.replace(None);
            } else if needs_secrets(&out) {
                // Asked already: the password given was wrong.
                if wifi.asking.replace(Some(ssid.clone())).as_deref() == Some(ssid.as_str()) {
                    wifi.show_note(&format!("{ssid}: wrong password?"));
                }
            } else {
                wifi.show_note(&format!("{ssid}: {}", first_line(&out)));
            }
            wifi.refresh(false);
        });
    }

    fn show_note(&self, text: &str) {
        self.note.set_label(text);
        self.note.set_visible(true);
    }
}

/// `$1` SSID, `$2` interface, `$3` passwd-file, `$4` key-mgmt. Exits as `nmcli
/// connection up` does, its message on stdout. The SSID is compared in full
/// (`-e no`: no `\:` escapes), so a profile named differently is still found.
const CONNECT_WITH_FILE: &str = r#"
ssid=$1 dev=$2 file=$3 mgmt=$4
uuid=
for u in $(nmcli -e no -g UUID,TYPE connection show | sed -n 's/:802-11-wireless$//p'); do
    if [ "$(nmcli -e no -g 802-11-wireless.ssid connection show uuid "$u")" = "$ssid" ]; then
        uuid=$u
        break
    fi
done
made=
if [ -z "$uuid" ]; then
    out=$(nmcli connection add type wifi con-name "$ssid" ifname "$dev" ssid "$ssid" wifi-sec.key-mgmt "$mgmt" 2>&1) || {
        echo "$out"
        exit 1
    }
    uuid=$(printf '%s\n' "$out" | sed -n 's/.*(\([0-9a-f-]\{36\}\)).*/\1/p' | tail -n 1)
    [ -n "$uuid" ] || { echo "$out"; exit 1; }
    made=1
fi
nmcli connection up uuid "$uuid" ifname "$dev" passwd-file "$file" && exit 0
status=$?
[ -n "$made" ] && nmcli connection delete uuid "$uuid" >/dev/null 2>&1
exit $status
"#;

/// The key management a new profile needs for nmcli's SECURITY; `None` for what a
/// password alone cannot join (802.1X, WEP).
fn key_mgmt(security: &str) -> Option<&'static str> {
    let has = |what: &str| security.split_whitespace().any(|s| s == what);
    if security.contains("802.1X") || has("WEP") {
        None
    } else if has("WPA3") && !has("WPA2") && !has("WPA1") {
        Some("sae")
    } else {
        Some("wpa-psk")
    }
}

/// nmcli's passwd-file line for a WPA key. A newline would end the value early;
/// a WPA key cannot hold one anyway.
fn passwd_file(password: &str) -> String {
    format!("802-11-wireless-security.psk:{}\n", password.replace(['\n', '\r'], ""))
}

fn glib_program(name: &str) -> Option<std::path::PathBuf> {
    gtk::glib::find_program_in_path(name)
}

/// `nmcli -t -e yes -f DEVICE,TYPE device`: the first "wifi" device.
fn wifi_device(out: &str) -> Option<String> {
    out.lines().find_map(|line| {
        let fields = split_terse(line);
        (fields.len() == 2 && fields[1] == "wifi").then(|| fields[0].clone())
    })
}

/// `nmcli -t -e yes -f IN-USE,SSID,SIGNAL,SECURITY device wifi list`: one entry
/// per SSID (the one in use, else the strongest), hidden networks left out; the
/// network in use first, then by signal.
pub fn parse_list(out: &str) -> Vec<Ap> {
    let mut aps: Vec<Ap> = Vec::new();
    for line in out.lines() {
        let f = split_terse(line);
        if f.len() != 4 || f[1].is_empty() {
            continue;
        }
        let security = if f[3] == "--" { String::new() } else { f[3].trim().to_owned() };
        let ap = Ap { ssid: f[1].clone(), signal: f[2].parse().unwrap_or(0), security, in_use: f[0] == "*" };
        match aps.iter_mut().find(|a| a.ssid == ap.ssid) {
            Some(seen) => {
                if (ap.in_use, ap.signal) > (seen.in_use, seen.signal) {
                    let in_use = seen.in_use || ap.in_use;
                    *seen = Ap { in_use, ..ap };
                } else {
                    seen.in_use |= ap.in_use;
                }
            }
            None => aps.push(ap),
        }
    }
    aps.sort_by(|a, b| (b.in_use, b.signal).cmp(&(a.in_use, a.signal)).then_with(|| a.ssid.cmp(&b.ssid)));
    aps
}

/// Splits a terse nmcli line on unescaped ':' and undoes `\:` and `\\`.
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    fields.last_mut().unwrap().push(next);
                }
            }
            ':' => fields.push(String::new()),
            c => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

/// nmcli's answer when the network needs a password it does not have, or the one
/// given was wrong (NetworkManager then reports missing secrets again).
fn needs_secrets(out: &str) -> bool {
    let out = out.to_lowercase();
    out.contains("secrets were required") || out.contains("password") || out.contains("no secrets")
}

fn first_line(out: &str) -> String {
    let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim();
    line.strip_prefix("Error: ").unwrap_or(line).to_owned()
}

fn detail(ap: &Ap, busy: bool) -> String {
    if busy {
        return if ap.in_use { t!("Disconnecting…") } else { t!("Connecting…") }.into();
    }
    let security = if ap.security.is_empty() { "Open" } else { ap.security.as_str() };
    if ap.in_use {
        t!("Connected · {} · {}%", security, ap.signal)
    } else {
        format!("{security} · {}%", ap.signal)
    }
}

/// The same steps as the sidebar's network tile.
fn signal_icon(strength: u8) -> &'static str {
    match strength {
        81.. => "signal_wifi_4_bar",
        61..=80 => "network_wifi_3_bar",
        41..=60 => "network_wifi_2_bar",
        21..=40 => "network_wifi_1_bar",
        _ => "signal_wifi_0_bar",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_management_for_security() {
        assert_eq!(key_mgmt("WPA2"), Some("wpa-psk"));
        assert_eq!(key_mgmt("WPA1 WPA2"), Some("wpa-psk"));
        assert_eq!(key_mgmt("WPA2 WPA3"), Some("wpa-psk"));
        assert_eq!(key_mgmt("WPA3"), Some("sae"));
        assert_eq!(key_mgmt("WPA2 802.1X"), None);
        assert_eq!(key_mgmt("WEP"), None);
    }

    #[test]
    fn passwd_file_is_one_line() {
        assert_eq!(passwd_file("a:b c"), "802-11-wireless-security.psk:a:b c\n");
        assert_eq!(passwd_file("x\ny"), "802-11-wireless-security.psk:xy\n");
    }

    #[test]
    fn terse_escapes() {
        assert_eq!(split_terse(r"*:Cafe\: free:72:WPA2"), ["*", "Cafe: free", "72", "WPA2"]);
        assert_eq!(split_terse(r" :a\\b::"), [" ", r"a\b", "", ""]);
    }

    #[test]
    fn finds_wifi_device() {
        let out = "enp35s0:ethernet\nwlan0:wifi\np2p-dev-wlan0:wifi-p2p\nlo:loopback\n";
        assert_eq!(wifi_device(out).as_deref(), Some("wlan0"));
        assert_eq!(wifi_device("enp35s0:ethernet\nlo:loopback\n"), None);
    }

    #[test]
    fn list_dedups_and_sorts() {
        let out = " :Neighbour:40:WPA2\n\
                   *:Home:65:WPA2\n \
                   :Home:80:WPA2\n \
                   ::90:WPA2\n \
                   :Cafe\\: free:55:\n \
                   :Old:30:--\n";
        let aps = parse_list(out);
        let names: Vec<_> = aps.iter().map(|a| a.ssid.as_str()).collect();
        assert_eq!(names, ["Home", "Cafe: free", "Neighbour", "Old"]);
        assert!(aps[0].in_use);
        assert_eq!(aps[0].signal, 65, "the access point in use, not the stronger one");
        assert!(aps[1].security.is_empty() && aps[3].security.is_empty());
    }

    #[test]
    fn errors() {
        assert!(needs_secrets("Error: Connection activation failed: Secrets were required, but not provided."));
        assert!(!needs_secrets("Error: No network with SSID 'x' found."));
        assert_eq!(first_line("\nError: No network with SSID 'x' found.\n"), "No network with SSID 'x' found.");
    }
}
