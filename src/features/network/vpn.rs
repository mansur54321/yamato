//! VPN / WireGuard bar button and dropdown panel for yamato's bar: separates
//! global full-tunnel VPNs (VLESS, wifi-vpn, OpenVPN, 0.0.0.0/0 WireGuard) from
//! local split-tunnel WireGuard profiles, highlights the bar only for active
//! global VPNs, and supports inspecting, adding and deleting profiles.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::{gdk, gio, glib, pango, prelude::*};
use serde::Deserialize;

use super::Network;
use crate::app::Shell;
use crate::features::quick;
use crate::panel::{Panel, Placement};
use crate::util::{self, Subscribers};
use crate::widgets::Reveal;

const NAME: &str = "vpn";
const WIFI_VPN_STATUS: &str = "/usr/local/libexec/wifi-vpn/status.py";
const WIFI_VPN_OFF: &str = "/usr/local/bin/wifi-vpn-power-off";
/// Adds, edits and deletes wifi-vpn profiles as root; it asks for the user's
/// password every time (`sudo -k -A`), so the panel alone cannot change them.
const PROFILES_TOOL: &str = "/usr/local/bin/wifi-vpn-profiles";
const LIST_MAX_HEIGHT: i32 = 380;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Local,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::Global => t!("Global VPN"),
            Scope::Local => t!("Local WG"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendKind {
    NmWireGuard,
    WgQuick,
    NmVpn,
    Vless,
    WifiVpn { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub kind: BackendKind,
    pub scope: Scope,
    pub active: bool,
}

impl Profile {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            BackendKind::NmWireGuard | BackendKind::WgQuick => "WireGuard",
            BackendKind::NmVpn => "VPN",
            BackendKind::Vless => t!("VLESS · manual"),
            BackendKind::WifiVpn { .. } => "wifi-vpn",
        }
    }

    fn backend_detail(&self) -> &'static str {
        match self.kind {
            BackendKind::WgQuick => "WireGuard · wg-quick",
            BackendKind::NmWireGuard => "WireGuard · NetworkManager",
            BackendKind::NmVpn => "VPN · NetworkManager",
            BackendKind::Vless => "VLESS · Xray TUN",
            BackendKind::WifiVpn { .. } => "wifi-vpn",
        }
    }
}

/// Live non-secret WireGuard runtime state parsed from `wg show all dump`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WgDump {
    pub listen_port: u16,
    pub endpoints: Vec<String>,
    pub allowed_ips: Vec<String>,
    pub latest_handshake: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub keepalive: Option<u32>,
}

impl WgDump {
    fn routes_default(&self) -> bool {
        self.allowed_ips.iter().any(|cidr| is_default_cidr(cidr))
    }
}

/// Non-secret WireGuard metadata cached on add (`~/.config/yamato/wg-meta/<name>.json`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct WgMeta {
    scope: String,
    address: String,
    endpoint: String,
    allowed_ips: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VpnState {
    pub profiles: Vec<Profile>,
    pub has_wifi_vpn: bool,
    pub wifi_vpn_active: bool,
}

impl VpnState {
    pub fn active_global_profiles(&self) -> Vec<&Profile> {
        self.profiles.iter().filter(|p| p.active && p.scope == Scope::Global).collect()
    }

    pub fn active_local_profiles(&self) -> Vec<&Profile> {
        self.profiles.iter().filter(|p| p.active && p.scope == Scope::Local).collect()
    }

    pub fn global_profiles(&self) -> Vec<&Profile> {
        self.profiles.iter().filter(|p| p.scope == Scope::Global).collect()
    }

    pub fn local_profiles(&self) -> Vec<&Profile> {
        self.profiles.iter().filter(|p| p.scope == Scope::Local).collect()
    }

    pub fn any_available(&self) -> bool {
        !self.profiles.is_empty() || self.has_wifi_vpn || can_add_any(self.has_wifi_vpn)
    }
}

pub struct VpnService {
    state: RefCell<VpnState>,
    wg_dump: RefCell<HashMap<String, WgDump>>,
    wg_addrs: RefCell<HashMap<String, String>>,
    scope_cache: RefCell<HashMap<String, Scope>>,
    last_used: RefCell<Option<String>>,
    busy: RefCell<HashSet<String>>,
    refreshing: Cell<bool>,
    refresh_pending: Cell<bool>,
    refreshed: Subscribers<()>,
    changed: Subscribers<VpnState>,
}

impl VpnService {
    fn new(shell: &Shell) -> Rc<Self> {
        let svc = Rc::new(Self {
            state: RefCell::default(),
            wg_dump: RefCell::default(),
            wg_addrs: RefCell::default(),
            scope_cache: RefCell::default(),
            last_used: RefCell::default(),
            busy: RefCell::default(),
            refreshing: Cell::new(false),
            refresh_pending: Cell::new(false),
            refreshed: Subscribers::default(),
            changed: Subscribers::default(),
        });
        if let Some(net) = shell.get::<Network>() {
            let weak = Rc::downgrade(&svc);
            let last_sig = RefCell::new(None);
            net.subscribe(move |state| {
                let Some(svc) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let sig = net_vpn_sig(state);
                if last_sig.borrow().as_ref() != Some(&sig) {
                    last_sig.replace(Some(sig));
                    svc.refresh();
                }
                glib::ControlFlow::Continue
            });
        } else {
            svc.refresh();
        }
        svc
    }

    pub fn state(&self) -> VpnState {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self, f: impl Fn(&VpnState) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    pub fn is_busy(&self, name: &str) -> bool {
        self.busy.borrow().contains(name)
    }

    pub fn profile_details(&self, profile: &Profile) -> Vec<(&'static str, String)> {
        let mut rows: Vec<(&'static str, String)> = vec![
            (t!("Type"), profile.backend_detail().to_owned()),
            (t!("Scope"), profile.scope.label().to_owned()),
        ];
        match &profile.kind {
            BackendKind::WgQuick | BackendKind::NmWireGuard => {
                let dump = self.wg_dump.borrow().get(&profile.name).cloned();
                let addr = self.wg_addrs.borrow().get(&profile.name).cloned();
                let meta = read_wg_meta(&profile.name);

                if let Some(a) = addr.filter(|s| !s.is_empty()).or_else(|| meta.as_ref().map(|m| m.address.clone()).filter(|s| !s.is_empty())) {
                    rows.push((t!("Address"), a));
                }
                if let Some(d) = &dump {
                    if !d.endpoints.is_empty() {
                        rows.push((t!("Server"), d.endpoints.join(", ")));
                    }
                    if !d.allowed_ips.is_empty() {
                        let sep = if d.allowed_ips.len() > 2 { "\n" } else { ", " };
                        rows.push((t!("Subnets"), d.allowed_ips.join(sep)));
                    }
                    rows.push(("Handshake", format_handshake(d.latest_handshake)));
                    rows.push((t!("Traffic"), format!("↓ {} · ↑ {}", format_bytes(d.rx_bytes), format_bytes(d.tx_bytes))));
                    if let Some(ka) = d.keepalive {
                        rows.push(("Keepalive", t!("{} sec", ka)));
                    }
                    if d.listen_port > 0 {
                        rows.push((t!("Port"), d.listen_port.to_string()));
                    }
                } else if let Some(m) = &meta {
                    if !m.endpoint.is_empty() {
                        rows.push((t!("Server"), m.endpoint.clone()));
                    }
                    if !m.allowed_ips.is_empty() {
                        rows.push((t!("Subnets"), m.allowed_ips.clone()));
                    }
                }
                if profile.kind == BackendKind::WgQuick {
                    rows.push((t!("Unit"), format!("wg-quick@{}.service", profile.name)));
                }
            }
            BackendKind::Vless => {
                if let Some(info) = read_vless_info(&profile.name) {
                    if !info.server.is_empty() {
                        rows.push((t!("Server"), info.server));
                    }
                    if !info.transport.is_empty() {
                        rows.push((t!("Transport"), info.transport));
                    }
                    if !info.sni.is_empty() {
                        rows.push(("SNI", info.sni));
                    }
                    if !info.flow.is_empty() {
                        rows.push(("Flow", info.flow));
                    }
                }
                if profile.active {
                    rows.push((t!("Interface"), "yamato-vless · 198.18.218.1".into()));
                }
            }
            BackendKind::NmVpn | BackendKind::WifiVpn { .. } => {
                rows.push((t!("Status"), if profile.active { tc!("vpn", "Connected") } else { tc!("vpn", "Disconnected") }.into()));
            }
        }
        rows
    }

    pub fn refresh(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            self.refresh_pending.set(true);
            return;
        }
        let has_nmcli = has_program_nmcli();
        let has_helper = Path::new(WIFI_VPN_STATUS).exists();
        let has_vless_bin = !has_helper && has_program_vless();
        let wg_units = read_wg_quick_units();
        let live_wg = read_live_wg_ifaces();

        if !has_nmcli && !has_helper && wg_units.is_empty() && live_wg.is_empty() && !has_vless_bin {
            self.refreshing.set(false);
            self.refresh_pending.set(false);
            self.refreshed.emit(&());
            return;
        }

        let weak = Rc::downgrade(self);
        let continue_with_wg = move |svc: Rc<VpnService>, nm_out: String, mut profiles: Vec<Profile>, has_wifi_vpn: bool, wifi_vpn_active: bool| {
            let live_wg = read_live_wg_ifaces();
            let wg_units = read_wg_quick_units();
            if live_wg.is_empty() {
                svc.wg_dump.borrow_mut().clear();
                svc.wg_addrs.borrow_mut().clear();
                let mut cache = svc.scope_cache.borrow_mut();
                let empty_dump = HashMap::new();
                let routes = read_default_route_ifaces();
                merge_wg_quick(&mut profiles, &wg_units, &live_wg, &empty_dump, &routes, &mut cache);
                if has_vless_bin {
                    add_vless_from_dir(&mut profiles, &nm_out);
                }
                drop(cache);
                svc.finish_refresh(VpnState { profiles, has_wifi_vpn, wifi_vpn_active });
                return;
            }
            // Fetch live WireGuard dump (endpoints, AllowedIPs, handshake, traffic) and addresses.
            let w = Rc::downgrade(&svc);
            quick::run(&["sudo", "-n", "wg", "show", "all", "dump"], move |ok_wg, out_wg| {
                let Some(svc) = w.upgrade() else { return };
                let dump = if ok_wg { parse_wg_dump(&out_wg) } else { HashMap::new() };
                let w2 = Rc::downgrade(&svc);
                quick::run(&["ip", "-br", "addr", "show", "type", "wireguard"], move |ok_ip, out_ip| {
                    let Some(svc) = w2.upgrade() else { return };
                    let addrs = if ok_ip { parse_ip_br_addrs(&out_ip) } else { HashMap::new() };
                    *svc.wg_dump.borrow_mut() = dump.clone();
                    *svc.wg_addrs.borrow_mut() = addrs;
                    let mut cache = svc.scope_cache.borrow_mut();
                    let routes = read_default_route_ifaces();
                    merge_wg_quick(&mut profiles, &wg_units, &live_wg, &dump, &routes, &mut cache);
                    if has_vless_bin {
                        add_vless_from_dir(&mut profiles, &nm_out);
                    }
                    drop(cache);
                    svc.finish_refresh(VpnState { profiles, has_wifi_vpn, wifi_vpn_active });
                });
            });
        };

        if has_nmcli {
            quick::run(&["nmcli", "-t", "-e", "yes", "-f", "NAME,TYPE,STATE", "connection", "show"], move |ok, out| {
                let Some(svc) = weak.upgrade() else { return };
                let mut profiles = if ok { parse_nm_profiles(&out) } else { Vec::new() };
                if has_helper {
                    let w = Rc::downgrade(&svc);
                    quick::run(&[WIFI_VPN_STATUS], move |ok_h, out_h| {
                        let Some(svc) = w.upgrade() else { return };
                        let wifi_active = append_wifi_vpn(&mut profiles, ok_h, &out_h);
                        continue_with_wg(svc, out, profiles, true, wifi_active);
                    });
                } else {
                    continue_with_wg(svc, out, profiles, false, false);
                }
            });
        } else if has_helper {
            quick::run(&[WIFI_VPN_STATUS], move |ok, out| {
                let Some(svc) = weak.upgrade() else { return };
                let mut profiles = Vec::new();
                let wifi_active = append_wifi_vpn(&mut profiles, ok, &out);
                continue_with_wg(svc, String::new(), profiles, true, wifi_active);
            });
        } else {
            continue_with_wg(self.clone(), String::new(), Vec::new(), false, false);
        }
    }

    fn finish_refresh(self: &Rc<Self>, next: VpnState) {
        self.refreshing.set(false);
        self.apply_state(next);
        if self.refresh_pending.replace(false) {
            self.refresh();
        }
    }

    fn apply_state(&self, next: VpnState) {
        self.refreshed.emit(&());
        if let Some(active) = next.profiles.iter().find(|p| p.active && p.scope == Scope::Global) {
            *self.last_used.borrow_mut() = Some(active.name.clone());
        }
        if *self.state.borrow() != next {
            *self.state.borrow_mut() = next.clone();
            self.changed.emit(&next);
        }
    }

    pub fn set_profile(self: &Rc<Self>, shell: &Shell, profile: &Profile, up: bool, done: impl FnOnce(Result<(), String>) + 'static) {
        if util::is_test() {
            log::info!("vpn: test mode, would set {} {}", profile.name, if up { "up" } else { "down" });
            shell.osd().show("鍵", &format!("{} {}", profile.name, if up { "on" } else { "off" }), None);
            return done(Ok(()));
        }
        if !self.busy.borrow_mut().insert(profile.name.clone()) {
            return;
        }
        if profile.scope == Scope::Global {
            *self.last_used.borrow_mut() = Some(profile.name.clone());
        }
        let state = self.state();
        self.changed.emit(&state);

        let name = profile.name.clone();
        let weak = Rc::downgrade(self);
        let s = shell.clone();
        let finish = move |ok: bool, out: String| {
            let Some(svc) = weak.upgrade() else { return };
            svc.busy.borrow_mut().remove(&name);
            svc.changed.emit(&svc.state());
            if ok {
                s.osd().show("鍵", &if up { t!("{} · connected", name) } else { t!("{} · disconnected", name) }, None);
                done(Ok(()));
            } else {
                done(Err(tool_error(&out).to_owned()));
            }
            svc.refresh();
        };

        match &profile.kind {
            BackendKind::Vless => {
                quick::run(&["yamato-vless", if up { "up" } else { "down" }, &profile.name], finish);
            }
            BackendKind::NmWireGuard | BackendKind::NmVpn => {
                let verb = if up { "up" } else { "down" };
                quick::run(&["nmcli", "connection", verb, "id", &profile.name], finish);
            }
            BackendKind::WgQuick => {
                let verb = if up { "start" } else { "stop" };
                let unit = format!("wg-quick@{}.service", profile.name);
                quick::run(&["systemctl", verb, &unit], finish);
            }
            BackendKind::WifiVpn { id } => {
                if up {
                    let unit = format!("wifi-vpn-select@{id}.service");
                    if self.state.borrow().wifi_vpn_active {
                        quick::run(&["systemctl", "start", &unit], finish);
                    } else {
                        quick::run(
                            &["sh", "-c", r#"systemctl start "$1" && systemctl start wifi-vpn-power@on.service"#, "sh", &unit],
                            finish,
                        );
                    }
                } else {
                    quick::run(&[WIFI_VPN_OFF], finish);
                }
            }
        }
    }

    pub fn delete_profile(self: &Rc<Self>, shell: &Shell, profile: &Profile, done: impl FnOnce(Result<(), String>) + 'static) {
        if util::is_test() {
            return done(Ok(()));
        }
        if !self.busy.borrow_mut().insert(profile.name.clone()) {
            return;
        }
        self.changed.emit(&self.state());

        let name = profile.name.clone();
        let weak = Rc::downgrade(self);
        let s = shell.clone();
        let finish = move |ok: bool, out: String| {
            let Some(svc) = weak.upgrade() else { return };
            svc.busy.borrow_mut().remove(&name);
            svc.changed.emit(&svc.state());
            if ok {
                svc.scope_cache.borrow_mut().remove(&name);
                s.osd().show("鍵", &t!("Deleted · {}", name), None);
                done(Ok(()));
            } else {
                done(Err(tool_error(&out).to_owned()));
            }
            svc.refresh();
        };

        match &profile.kind {
            BackendKind::Vless => {
                quick::run(&["yamato-vless", "delete", &profile.name], finish);
            }
            BackendKind::WgQuick => {
                quick::run(&["yamato-wg-profile", "delete", &profile.name], finish);
            }
            BackendKind::NmWireGuard | BackendKind::NmVpn => {
                quick::run(&["nmcli", "connection", "delete", "id", &profile.name], finish);
            }
            BackendKind::WifiVpn { id } => {
                quick::run(&[PROFILES_TOOL, "delete", id], finish);
            }
        }
    }

    pub fn toggle_quick(self: &Rc<Self>, shell: &Shell) {
        let state = self.state();
        let globals: Vec<&Profile> = state.global_profiles();
        if globals.iter().any(|p| p.kind == BackendKind::Vless) {
            let _ = shell.toggle_panel(NAME);
            return;
        }
        if let Some(active) = globals.iter().rev().find(|p| p.active) {
            self.set_profile(shell, active, false, |_| {});
            return;
        }
        let target = self
            .last_used
            .borrow()
            .as_deref()
            .and_then(|name| globals.iter().copied().find(|p| p.name == name))
            .or_else(|| globals.first().copied());
        if let Some(p) = target {
            self.set_profile(shell, p, true, |_| {});
        } else {
            let _ = shell.toggle_panel(NAME);
        }
    }

    pub fn disconnect_global(self: &Rc<Self>, shell: &Shell) {
        let active: Vec<Profile> = self
            .state()
            .profiles
            .into_iter()
            .filter(|p| p.active && p.scope == Scope::Global)
            .collect();
        for p in active {
            self.set_profile(shell, &p, false, |_| {});
        }
    }

    pub fn disconnect_all(self: &Rc<Self>, shell: &Shell) {
        let active: Vec<Profile> = self.state().profiles.into_iter().filter(|p| p.active).collect();
        for p in active {
            self.set_profile(shell, &p, false, |_| {});
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct WifiVpnReply {
    available: bool,
    active: bool,
    profiles: Vec<WifiVpnProfile>,
    selected_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WifiVpnProfile {
    id: String,
    name: String,
}

fn append_wifi_vpn(profiles: &mut Vec<Profile>, ok: bool, out: &str) -> bool {
    if ok
        && let Ok(parsed) = serde_json::from_str::<WifiVpnReply>(out)
        && parsed.available
    {
        for p in parsed.profiles {
            profiles.push(Profile {
                name: p.name,
                active: parsed.active && p.id == parsed.selected_id,
                scope: Scope::Global,
                kind: BackendKind::WifiVpn { id: p.id },
            });
        }
        return parsed.active;
    }
    false
}

/// Parses `nmcli -t -e yes -f NAME,TYPE,STATE connection show` keeping WireGuard & VPN entries.
/// Deduplicates duplicate connection names (keeping an activated one when present).
fn parse_nm_profiles(out: &str) -> Vec<Profile> {
    let mut list: Vec<Profile> = Vec::new();
    for line in out.lines() {
        let parts = split_escaped(line);
        if parts.len() < 3 {
            continue;
        }
        let (kind, scope) = match parts[1].as_str() {
            "wireguard" => (BackendKind::NmWireGuard, Scope::Local),
            "vpn" => (BackendKind::NmVpn, Scope::Global),
            _ => continue,
        };
        let active = parts[2] == "activated";
        if let Some(existing) = list.iter_mut().find(|p| p.name == parts[0] && p.kind == kind) {
            existing.active |= active;
        } else {
            list.push(Profile { name: parts[0].clone(), kind, scope, active });
        }
    }
    list.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.cmp(&b.name)));
    list
}

fn is_safe_wg_name(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name != "."
        && name != ".."
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

fn is_default_cidr(cidr: &str) -> bool {
    matches!(cidr.trim(), "0.0.0.0/0" | "::/0")
}

/// True if `iface` corresponds to a systemd `wg-quick@<iface>.service` unit.
pub(super) fn is_wg_quick_unit(iface: &str) -> bool {
    is_safe_wg_name(iface) && read_wg_quick_units().contains(iface)
}

/// Enabled `wg-quick@<name>.service` unit names from systemd's `.wants` directories.
fn read_wg_quick_units() -> BTreeSet<String> {
    const DIRS: &[&str] = &[
        "/etc/systemd/system/multi-user.target.wants",
        "/etc/systemd/system/wg-quick.target.wants",
    ];
    let mut out = BTreeSet::new();
    for dir in DIRS {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            if let Some(iface) = s.strip_prefix("wg-quick@").and_then(|s| s.strip_suffix(".service"))
                && is_safe_wg_name(iface)
            {
                out.insert(iface.to_owned());
            }
        }
    }
    out
}

/// Currently UP kernel WireGuard interfaces from `/sys/class/net` (`DEVTYPE=wireguard`, `IFF_UP`).
fn read_live_wg_ifaces() -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(uevent) = std::fs::read_to_string(path.join("uevent")) else { continue };
        if !uevent.lines().any(|l| l == "DEVTYPE=wireguard") {
            continue;
        }
        let flags = std::fs::read_to_string(path.join("flags"))
            .ok()
            .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
            .unwrap_or(0);
        if flags & 0x1 != 0
            && let Some(name) = entry.file_name().to_str()
            && is_safe_wg_name(name)
        {
            out.insert(name.to_owned());
        }
    }
    out
}

/// Interfaces currently carrying a default IPv4 route in `/proc/net/route`.
fn read_default_route_ifaces() -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(text) = std::fs::read_to_string("/proc/net/route") else { return out };
    for line in text.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let (Some(iface), Some(dest), _, _, _, _, _, Some(mask)) =
            (cols.next(), cols.next(), cols.next(), cols.next(), cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        if dest == "00000000" && mask == "00000000" {
            out.insert(iface.to_owned());
        }
    }
    out
}

/// Parses `wg show all dump` (non-secret runtime fields only).
fn parse_wg_dump(out: &str) -> HashMap<String, WgDump> {
    let mut map: HashMap<String, WgDump> = HashMap::new();
    for line in out.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        match cols.len() {
            5 => {
                let entry = map.entry(cols[0].to_owned()).or_default();
                entry.listen_port = cols[3].parse().unwrap_or(0);
            }
            9 => {
                let entry = map.entry(cols[0].to_owned()).or_default();
                if cols[3] != "(none)" && !cols[3].is_empty() && !entry.endpoints.iter().any(|e| e == cols[3]) {
                    entry.endpoints.push(cols[3].to_owned());
                }
                if cols[4] != "(none)" {
                    for ip in cols[4].split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if !entry.allowed_ips.iter().any(|x| x == ip) {
                            entry.allowed_ips.push(ip.to_owned());
                        }
                    }
                }
                let hs: u64 = cols[5].parse().unwrap_or(0);
                if hs > entry.latest_handshake {
                    entry.latest_handshake = hs;
                }
                entry.rx_bytes = entry.rx_bytes.saturating_add(cols[6].parse().unwrap_or(0));
                entry.tx_bytes = entry.tx_bytes.saturating_add(cols[7].parse().unwrap_or(0));
                if let Ok(ka) = cols[8].parse::<u32>()
                    && ka > 0
                {
                    entry.keepalive = Some(ka);
                }
            }
            _ => {}
        }
    }
    map
}

/// Parses `ip -br addr show type wireguard` into `iface -> "10.20.0.3/32 ..."`.
fn parse_ip_br_addrs(out: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let _state = parts.next();
        let addrs: Vec<&str> = parts.collect();
        if !addrs.is_empty() {
            map.insert(name.to_owned(), addrs.join(", "));
        }
    }
    map
}

fn read_wg_meta(name: &str) -> Option<WgMeta> {
    if !is_safe_wg_name(name) {
        return None;
    }
    let path = util::config_dir().join("wg-meta").join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn classify_wg_scope(
    name: &str,
    dump: &HashMap<String, WgDump>,
    default_routes: &HashSet<String>,
    cache: &mut HashMap<String, Scope>,
) -> Scope {
    if let Some(d) = dump.get(name) {
        let scope = if d.routes_default() { Scope::Global } else { Scope::Local };
        cache.insert(name.to_owned(), scope);
        return scope;
    }
    if default_routes.contains(name) {
        cache.insert(name.to_owned(), Scope::Global);
        return Scope::Global;
    }
    if let Some(meta) = read_wg_meta(name) {
        let scope = if meta.scope == "global" { Scope::Global } else { Scope::Local };
        cache.insert(name.to_owned(), scope);
        return scope;
    }
    cache.get(name).copied().unwrap_or(Scope::Local)
}

/// Merges systemd `wg-quick@<name>.service` units and unmanaged live kernel WireGuard
/// interfaces into `profiles`, preferring `WgQuick` over duplicate NM entries so toggling
/// runs `systemctl start/stop` (preserving PostUp/PostDown rules), and classifies scope.
fn merge_wg_quick(
    profiles: &mut Vec<Profile>,
    units: &BTreeSet<String>,
    live_ifaces: &HashSet<String>,
    dump: &HashMap<String, WgDump>,
    default_routes: &HashSet<String>,
    scope_cache: &mut HashMap<String, Scope>,
) {
    for name in units {
        let active = live_ifaces.contains(name);
        let scope = classify_wg_scope(name, dump, default_routes, scope_cache);
        if let Some(existing) = profiles
            .iter_mut()
            .find(|p| p.name == *name && matches!(p.kind, BackendKind::NmWireGuard | BackendKind::WgQuick))
        {
            existing.kind = BackendKind::WgQuick;
            existing.active = active;
            existing.scope = scope;
        } else if !profiles.iter().any(|p| p.name == *name) {
            profiles.push(Profile { name: name.clone(), kind: BackendKind::WgQuick, scope, active });
        }
    }
    for p in profiles.iter_mut() {
        if p.kind == BackendKind::NmWireGuard {
            p.scope = classify_wg_scope(&p.name, dump, default_routes, scope_cache);
        }
    }
    let mut extra: Vec<&String> = live_ifaces
        .iter()
        .filter(|name| !profiles.iter().any(|p| p.name == **name))
        .collect();
    extra.sort();
    for name in extra {
        let scope = classify_wg_scope(name, dump, default_routes, scope_cache);
        profiles.push(Profile { name: name.clone(), kind: BackendKind::WgQuick, scope, active: true });
    }
    profiles.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.cmp(&b.name)));
}

#[derive(Default)]
struct VlessInfo {
    server: String,
    transport: String,
    sni: String,
    flow: String,
}

/// Reads non-secret display fields from `~/.config/yamato/vless/<name>.json`.
fn read_vless_info(name: &str) -> Option<VlessInfo> {
    if !(1..=56).contains(&name.len()) || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return None;
    }
    let path = util::config_dir().join("vless").join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let ob = v.get("outbounds")?.as_array()?.first()?;
    let vnext = ob.get("settings")?.get("vnext")?.as_array()?.first()?;
    let addr = vnext.get("address").and_then(|x| x.as_str()).unwrap_or_default();
    let port = vnext.get("port").and_then(|x| x.as_u64()).unwrap_or(0);
    let server = if !addr.is_empty() && port > 0 { format!("{addr}:{port}") } else { addr.to_owned() };
    let flow = vnext
        .get("users")
        .and_then(|x| x.as_array())
        .and_then(|a| a.first())
        .and_then(|u| u.get("flow"))
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_owned();
    let ss = ob.get("streamSettings");
    let net = ss.and_then(|s| s.get("network")).and_then(|x| x.as_str()).unwrap_or_default();
    let sec = ss.and_then(|s| s.get("security")).and_then(|x| x.as_str()).unwrap_or_default();
    let transport = match (net.is_empty(), sec.is_empty()) {
        (false, false) => format!("{net} · {sec}"),
        (false, true) => net.to_owned(),
        (true, false) => sec.to_owned(),
        (true, true) => String::new(),
    };
    let sni = ss
        .and_then(|s| s.get("realitySettings").or_else(|| s.get("tlsSettings")))
        .and_then(|r| r.get("serverName"))
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_owned();
    Some(VlessInfo { server, transport, sni, flow })
}

fn add_vless_from_dir(profiles: &mut Vec<Profile>, nm: &str) {
    let dir = util::config_dir().join("vless");
    if let Ok(files) = std::fs::read_dir(dir) {
        let paths = files.flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_file()));
        add_vless(profiles, nm, paths.map(|f| f.file_name().to_string_lossy().into_owned()));
    }
}

// A desktop VLESS connection only exists in NetworkManager while running.
// Enumerate filenames only. Neither the panel nor its IPC read the links.
fn add_vless(profiles: &mut Vec<Profile>, nm: &str, files: impl Iterator<Item = String>) {
    let mut manual = Vec::new();
    for file in files {
        let Some(name) = file.strip_suffix(".json") else { continue };
        if !(1..=56).contains(&name.len())
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || profiles.iter().any(|p| p.name == name)
        {
            continue;
        }
        let active_line = format!("Yamato VLESS {name}:tun:activated");
        manual.push(Profile {
            name: name.into(),
            kind: BackendKind::Vless,
            scope: Scope::Global,
            active: nm.lines().any(|s| s == active_line),
        });
    }
    manual.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.cmp(&b.name)));
    profiles.splice(..0, manual);
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_handshake(epoch: u64) -> String {
    if epoch == 0 {
        return t!("none").into();
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let age = now.saturating_sub(epoch);
    if age < 60 {
        t!("{} sec ago", age)
    } else if age < 3600 {
        t!("{} min {} sec ago", age / 60, age % 60)
    } else {
        t!("{} h {} min ago", age / 3600, (age % 3600) / 60)
    }
}

fn split_escaped(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for ch in line.chars() {
        if esc {
            cur.push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == ':' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

fn has_program_nmcli() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| glib::find_program_in_path("nmcli").is_some())
}

fn has_program_vless() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| glib::find_program_in_path("yamato-vless").is_some())
}

fn has_program_wg_profile() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| glib::find_program_in_path("yamato-wg-profile").is_some())
}

fn can_edit_wifi_vpn() -> bool {
    Path::new(PROFILES_TOOL).exists()
}

fn can_add_any(has_wifi_vpn: bool) -> bool {
    (has_wifi_vpn && can_edit_wifi_vpn()) || (!has_wifi_vpn && has_program_vless()) || has_program_wg_profile()
}

pub fn init(shell: &Shell) {
    let svc = VpnService::new(shell);
    shell.provide(svc.clone());
    shell.register_panel(NAME, build_panel);
    shell.register_command(
        NAME,
        "[status|info <name>|up <name>|down <name>|toggle <name>|off]  manage VPN / WireGuard tunnels",
        move |shell, args| {
            let state = svc.state();
            let format_list = || {
                if state.profiles.is_empty() {
                    return "no VPN profiles".to_owned();
                }
                let lines: Vec<String> = state
                    .profiles
                    .iter()
                    .map(|p| {
                        let tag = match p.scope {
                            Scope::Global => "global",
                            Scope::Local => "local",
                        };
                        format!("{} [{tag} · {}] {}", p.name, p.kind_label(), if p.active { "on" } else { "off" })
                    })
                    .collect();
                lines.join("\n")
            };
            match args {
                [] => Ok(format_list()),
                [cmd] if cmd == "status" => Ok(format_list()),
                [cmd, name] if cmd == "info" => {
                    let Some(p) = state.profiles.iter().find(|p| p.name == *name) else {
                        return Err(format!("unknown VPN profile `{name}`"));
                    };
                    let lines: Vec<String> = svc
                        .profile_details(p)
                        .into_iter()
                        .map(|(k, v)| format!("{k}: {}", v.replace('\n', ", ")))
                        .collect();
                    Ok(lines.join("\n"))
                }
                [cmd] if cmd == "off" => {
                    svc.disconnect_all(shell);
                    Ok("disconnecting all VPNs".into())
                }
                [cmd, name] if matches!(cmd.as_str(), "up" | "down" | "toggle") => {
                    let Some(p) = state.profiles.iter().find(|p| p.name == *name) else {
                        return Err(format!("unknown VPN profile `{name}`"));
                    };
                    let up = match cmd.as_str() {
                        "up" => true,
                        "down" => false,
                        _ => !p.active,
                    };
                    svc.set_profile(shell, p, up, |_| {});
                    Ok(format!("{name} → {}", if up { "up" } else { "down" }))
                }
                _ => Err("usage: vpn [status|info <name>|up <name>|down <name>|toggle <name>|off]".into()),
            }
        },
    );
}

/// Bar button for yamato's bar: highlights ONLY when a global VPN is active.
/// Local WireGuard tunnels stay quiet in the bar and are shown in the tooltip/panel.
pub fn vpn(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(svc) = shell.get::<VpnService>() else {
        return util::placeholder(NAME);
    };
    let glyph = util::icon("vpn_key");
    let count = gtk::Label::builder().css_classes(["vpn-count", "pixel"]).visible(false).build();
    let row = gtk::Box::builder().css_classes(["vpn-bar-box"]).build();
    row.append(&glyph);
    row.append(&count);
    let button = gtk::Button::builder()
        .css_classes(["module", "vpn"])
        .child(&row)
        .visible(false)
        .build();
    shell.anchor_panel(NAME, &button);
    util::set_pointer(&button);

    let click = gtk::GestureClick::builder()
        .button(0)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let (s, v) = (shell.clone(), svc.clone());
    click.connect_pressed(move |g, _, _, _| match g.current_button() {
        gdk::BUTTON_PRIMARY => {
            if let Err(e) = s.toggle_panel(NAME) {
                log::warn!("vpn: {e}");
            }
        }
        gdk::BUTTON_SECONDARY => v.toggle_quick(&s),
        _ => {}
    });
    button.add_controller(click);

    let update = {
        let (btn, glyph, count) = (button.downgrade(), glyph.downgrade(), count.downgrade());
        move |state: &VpnState| {
            let (Some(btn), Some(glyph), Some(count)) = (btn.upgrade(), glyph.upgrade(), count.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            btn.set_visible(state.any_available());
            let global_active = state.active_global_profiles();
            let local_active = state.active_local_profiles();
            let n = global_active.len();
            if n > 0 {
                glyph.add_css_class("accent");
                glyph.remove_css_class("dim");
                btn.add_css_class("active");
            } else {
                glyph.remove_css_class("accent");
                glyph.add_css_class("dim");
                btn.remove_css_class("active");
            }
            count.set_visible(n > 0);
            if n > 0 {
                let s = n.to_string();
                if count.label() != s {
                    count.set_label(&s);
                }
            }
            let tip = build_tooltip(&global_active, &local_active);
            if btn.tooltip_text().as_deref() != Some(tip.as_str()) {
                btn.set_tooltip_text(Some(&tip));
            }
            glib::ControlFlow::Continue
        }
    };
    update(&svc.state());
    svc.subscribe(update);
    button.upcast()
}

fn build_tooltip(global_active: &[&Profile], local_active: &[&Profile]) -> String {
    let mut parts = Vec::new();
    if global_active.is_empty() {
        if local_active.is_empty() {
            return t!("VPN is off · Choose a profile").into();
        }
        parts.push(t!("Global VPN is off").to_owned());
    } else {
        let names = global_active.iter().map(|p| format!("• {}", p.name)).collect::<Vec<_>>().join("\n");
        parts.push(t!("Global VPN · {}\n{}", global_active.len(), names));
    }
    if !local_active.is_empty() {
        let names = local_active.iter().map(|p| format!("• {}", p.name)).collect::<Vec<_>>().join("\n");
        parts.push(t!("Local WG tunnels · {}\n{}", local_active.len(), names));
    }
    parts.join("\n")
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FormMode {
    Vless,
    WireGuard,
    WifiVpn { editing_id: Option<String> },
}

struct PanelView {
    shell: Shell,
    svc: Option<Rc<VpnService>>,
    root: gtk::Box,
    head_glyph: gtk::Label,
    subtitle: gtk::Label,
    global_section: gtk::Box,
    global_list: gtk::Box,
    local_section: gtk::Box,
    local_list: gtk::Box,
    empty_label: gtk::Label,
    disconnect_global: gtk::Button,
    note: gtk::Label,
    open: Cell<bool>,
    add: gtk::Button,
    form: ProfileForm,
    form_mode: RefCell<Option<FormMode>>,
    expanded_info: RefCell<Option<String>>,
    confirm_delete: RefCell<Option<String>>,
    working: Cell<bool>,
    picking_file: Cell<bool>,
}

/// Add / edit profile form under the lists (supports VLESS, WireGuard and wifi-vpn).
struct ProfileForm {
    root: gtk::Box,
    title: gtk::Label,
    type_bar: gtk::Box,
    btn_vless: gtk::Button,
    btn_wg: gtk::Button,
    name: gtk::Entry,
    link: gtk::PasswordEntry,
    wg_box: gtk::Box,
    pick_file: gtk::Button,
    wg_text: gtk::TextView,
    wg_autostart: gtk::CheckButton,
    hint: gtk::Label,
    save: gtk::Button,
    delete: gtk::Button,
    cancel: gtk::Button,
}

impl ProfileForm {
    fn new() -> Self {
        let title = gtk::Label::builder().xalign(0.0).css_classes(["section-title"]).build();
        let btn_vless = gtk::Button::builder().label(t!("VLESS (global)")).css_classes(["chip", "vpn-type-chip"]).build();
        let btn_wg = gtk::Button::builder().label("WireGuard").css_classes(["chip", "vpn-type-chip"]).build();
        let type_bar = gtk::Box::builder().css_classes(["vpn-type-bar"]).visible(false).build();
        type_bar.append(&btn_vless);
        type_bar.append(&btn_wg);

        let name = gtk::Entry::builder().placeholder_text(t!("Name")).css_classes(["net-dns-entry"]).build();
        let link = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .css_classes(["net-dns-entry"])
            .build();

        let pick_file = gtk::Button::builder().label(t!("Choose .conf")).css_classes(["chip"]).halign(gtk::Align::Start).build();
        let wg_text = gtk::TextView::builder()
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .css_classes(["vpn-wg-text"])
            .build();
        let wg_scroll = gtk::ScrolledWindow::builder()
            .child(&wg_text)
            .min_content_height(104)
            .max_content_height(140)
            .css_classes(["vpn-wg-scroll"])
            .build();
        let wg_autostart = gtk::CheckButton::builder()
            .label(t!("Start automatically at system startup"))
            .css_classes(["vpn-autostart"])
            .build();
        let wg_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["vpn-wg-box"])
            .visible(false)
            .build();
        wg_box.append(&pick_file);
        wg_box.append(&wg_scroll);
        wg_box.append(&wg_autostart);

        let save = gtk::Button::builder().label(t!("Save")).css_classes(["chip"]).build();
        let delete = gtk::Button::builder().label(t!("Delete")).css_classes(["chip", "vpn-delete"]).build();
        let cancel = gtk::Button::builder().label(t!("Cancel")).css_classes(["chip"]).build();
        for b in [&btn_vless, &btn_wg, &pick_file, &save, &delete, &cancel] {
            util::set_pointer(b);
        }
        let buttons = gtk::Box::builder().css_classes(["vpn-form-buttons"]).halign(gtk::Align::End).build();
        buttons.append(&delete);
        buttons.append(&cancel);
        buttons.append(&save);
        let hint = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim", "vpn-row-detail"])
            .build();
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["panel-section", "vpn-form"])
            .visible(false)
            .build();
        root.append(&title);
        root.append(&type_bar);
        root.append(&name);
        root.append(&link);
        root.append(&wg_box);
        root.append(&hint);
        root.append(&buttons);
        Self {
            root,
            title,
            type_bar,
            btn_vless,
            btn_wg,
            name,
            link,
            wg_box,
            pick_file,
            wg_text,
            wg_autostart,
            hint,
            save,
            delete,
            cancel,
        }
    }
}

fn build_panel(shell: &Shell) -> Panel {
    let svc = shell.get::<VpnService>();
    let head_glyph = gtk::Label::builder()
        .label("vpn_key")
        .valign(gtk::Align::Center)
        .css_classes(["vpn-head-glyph", "icon", "dim"])
        .build();
    let title = gtk::Label::builder().label("VPN").xalign(0.0).css_classes(["panel-title"]).build();
    let subtitle = gtk::Label::builder().xalign(0.0).css_classes(["dim"]).build();
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    names.append(&title);
    names.append(&subtitle);
    let refresh = gtk::Button::builder()
        .child(&util::icon("refresh"))
        .css_classes(["icon-button"])
        .tooltip_text(t!("Refresh profiles"))
        .focus_on_click(false)
        .build();
    util::set_pointer(&refresh);
    let add = gtk::Button::builder()
        .child(&util::icon("add"))
        .css_classes(["icon-button"])
        .tooltip_text(t!("Add a profile"))
        .focus_on_click(false)
        .visible(false)
        .build();
    util::set_pointer(&add);
    let head = gtk::Box::builder().css_classes(["vpn-head"]).build();
    head.append(&head_glyph);
    head.append(&names);
    head.append(&add);
    head.append(&refresh);

    let global_list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-list"]).build();
    let global_section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["panel-section"]).build();
    global_section.append(&gtk::Label::builder().label(t!("Global VPN")).xalign(0.0).css_classes(["section-title"]).build());
    global_section.append(&global_list);

    let local_list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-list"]).build();
    let local_section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["panel-section"]).build();
    local_section.append(&gtk::Label::builder().label(t!("Local WG tunnels")).xalign(0.0).css_classes(["section-title"]).build());
    local_section.append(&local_list);

    let empty_label = gtk::Label::builder()
        .label(t!("No WireGuard or VPN profiles found"))
        .xalign(0.0)
        .css_classes(["dim"])
        .visible(false)
        .build();

    let sections = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-sections"]).build();
    sections.append(&global_section);
    sections.append(&local_section);
    sections.append(&empty_label);

    let scroll = gtk::ScrolledWindow::builder()
        .child(&sections)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(LIST_MAX_HEIGHT)
        .build();

    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["vpn-note", "urgent"]).visible(false).build();
    let disconnect_global = gtk::Button::builder()
        .label(t!("Disconnect global VPNs"))
        .css_classes(["chip", "vpn-off-all"])
        .halign(gtk::Align::End)
        .visible(false)
        .build();
    util::set_pointer(&disconnect_global);

    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-panel"]).build();
    let form = ProfileForm::new();
    root.append(&head);
    root.append(&scroll);
    root.append(&form.root);
    root.append(&note);
    root.append(&disconnect_global);

    let view = Rc::new(PanelView {
        shell: shell.clone(),
        svc: svc.clone(),
        root,
        head_glyph,
        subtitle,
        global_section,
        global_list,
        local_section,
        local_list,
        empty_label,
        disconnect_global: disconnect_global.clone(),
        note,
        open: Cell::new(false),
        add: add.clone(),
        form,
        form_mode: RefCell::default(),
        expanded_info: RefCell::default(),
        confirm_delete: RefCell::default(),
        working: Cell::new(false),
        picking_file: Cell::new(false),
    });
    {
        let weak = Rc::downgrade(&view);
        add.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.open_add_form();
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.btn_vless.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                let mode = if view.svc.as_ref().is_some_and(|s| s.state().has_wifi_vpn && can_edit_wifi_vpn()) {
                    FormMode::WifiVpn { editing_id: None }
                } else {
                    FormMode::Vless
                };
                view.set_form_mode(mode, None);
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.btn_wg.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.set_form_mode(FormMode::WireGuard, None);
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.pick_file.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.pick_wg_conf();
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.cancel.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.close_form();
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.save.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.save();
            }
        });
        let weak = Rc::downgrade(&view);
        view.form.delete.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.delete_wifi_vpn_from_form();
            }
        });
    }

    if let Some(s) = &svc {
        let s_ref = s.clone();
        refresh.connect_clicked(move |button| {
            button.set_sensitive(false);
            button.set_child(Some(&util::spinner()));
            s_ref.refresh();
        });
        let icon = refresh.downgrade();
        s.refreshed.add(move |_| {
            let Some(button) = icon.upgrade() else { return glib::ControlFlow::Break };
            if !button.is_sensitive() {
                button.set_child(Some(&util::icon("refresh")));
                button.set_sensitive(true);
            }
            glib::ControlFlow::Continue
        });
        let (s_off, sh) = (s.clone(), shell.clone());
        disconnect_global.connect_clicked(move |_| s_off.disconnect_global(&sh));
        let weak = Rc::downgrade(&view);
        s.subscribe(move |_| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            if view.open.get() {
                view.render();
            }
            glib::ControlFlow::Continue
        });
        // Re-render when refresh finishes even if active flags didn't change (fresh WG stats/handshake).
        let weak = Rc::downgrade(&view);
        s.refreshed.add(move |_| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            if view.open.get() && view.expanded_info.borrow().is_some() {
                view.render();
            }
            glib::ControlFlow::Continue
        });
    }

    let panel = Panel::new(shell, NAME, Placement::TopRight, Reveal::Down, &view.root);
    let opened = view.clone();
    panel.connect_opened(move || {
        opened.open.set(true);
        opened.note.set_visible(false);
        if let Some(s) = &opened.svc {
            s.refresh();
        }
        opened.render();
    });
    let closed = view.clone();
    panel.connect_closed(move || {
        closed.open.set(false);
        closed.confirm_delete.replace(None);
        if !closed.working.get() && !closed.picking_file.get() {
            closed.close_form();
            closed.expanded_info.replace(None);
        }
    });
    let hidden = view.clone();
    panel.connect_hidden(move || {
        clear_box(&hidden.global_list);
        clear_box(&hidden.local_list);
        util::trim_heap();
    });
    panel
}

fn clear_box(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

impl PanelView {
    fn render(self: &Rc<Self>) {
        let state = self.svc.as_ref().map(|s| s.state()).unwrap_or_default();
        let global_active = state.active_global_profiles();
        let local_active = state.active_local_profiles();
        let globals = state.global_profiles();
        let locals = state.local_profiles();

        if global_active.is_empty() {
            self.head_glyph.remove_css_class("accent");
            self.head_glyph.add_css_class("dim");
        } else {
            self.head_glyph.add_css_class("accent");
            self.head_glyph.remove_css_class("dim");
        }

        let sub = match (global_active.as_slice(), local_active.len()) {
            ([], 0) => tc!("vpn", "Disconnected").into(),
            ([], l) => t!("Global off · Local WG tunnels · {}", l),
            ([one], 0) => t!("Connected · {}", one.name),
            ([one], l) => format!("{} · WG: {l}", one.name),
            (many, 0) => t!("Global connections · {}", many.len()),
            (many, l) => t!("Global · {} · WG: {}", many.len(), l),
        };
        self.subtitle.set_label(&sub);
        self.disconnect_global.set_visible(global_active.len() >= 2);
        self.add.set_visible(can_add_any(state.has_wifi_vpn));

        clear_box(&self.global_list);
        clear_box(&self.local_list);

        self.global_section.set_visible(!globals.is_empty());
        for profile in &globals {
            self.global_list.append(&self.row(profile));
        }
        self.local_section.set_visible(!locals.is_empty());
        for profile in &locals {
            self.local_list.append(&self.row(profile));
        }
        self.empty_label.set_visible(globals.is_empty() && locals.is_empty());
    }

    fn row(self: &Rc<Self>, profile: &Profile) -> gtk::Box {
        let busy = self.svc.as_ref().is_some_and(|s| s.is_busy(&profile.name));
        let expanded = self.expanded_info.borrow().as_deref() == Some(profile.name.as_str());

        let name = gtk::Label::builder()
            .label(&profile.name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(22)
            .css_classes(["vpn-row-name"])
            .build();
        let status_text = if busy {
            if profile.active { t!("Disconnecting…") } else { t!("Connecting…") }
        } else if profile.active {
            tc!("vpn", "Connected")
        } else {
            tc!("vpn", "Disconnected")
        };
        let detail = gtk::Label::builder()
            .label(format!("{} · {status_text}", profile.kind_label()))
            .xalign(0.0)
            .css_classes(["dim", "vpn-row-detail"])
            .build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        text.append(&name);
        text.append(&detail);

        let info_btn = gtk::Button::builder()
            .child(&util::icon("info"))
            .css_classes(if expanded { vec!["icon-button", "active"] } else { vec!["icon-button"] })
            .tooltip_text(t!("Details and controls"))
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .build();
        util::set_pointer(&info_btn);
        {
            let (weak, pname) = (Rc::downgrade(self), profile.name.clone());
            info_btn.connect_clicked(move |_| {
                let Some(view) = weak.upgrade() else { return };
                view.confirm_delete.replace(None);
                let next = if view.expanded_info.borrow().as_deref() == Some(pname.as_str()) {
                    None
                } else {
                    Some(pname.clone())
                };
                view.expanded_info.replace(next);
                view.render();
            });
        }

        let switch = gtk::Switch::builder()
            .active(profile.active)
            .state(profile.active)
            .sensitive(!busy)
            .valign(gtk::Align::Center)
            .build();
        util::set_pointer(&switch);
        let (weak, p) = (Rc::downgrade(self), profile.clone());
        switch.connect_state_set(move |_, on| {
            let Some(view) = weak.upgrade() else { return glib::Propagation::Proceed };
            let Some(svc) = &view.svc else { return glib::Propagation::Stop };
            if on == p.active {
                return glib::Propagation::Proceed;
            }
            let w = Rc::downgrade(&view);
            svc.set_profile(&view.shell, &p, on, move |r| {
                if let (Some(view), Err(e)) = (w.upgrade(), r) {
                    view.show_note(&e);
                }
            });
            glib::Propagation::Stop
        });

        let mut classes = vec!["row", "vpn-row"];
        if profile.active {
            match profile.scope {
                Scope::Global => classes.push("selected"),
                Scope::Local => classes.push("vpn-local-on"),
            }
        }
        let row = gtk::Box::builder().css_classes(classes).build();
        row.append(&text);
        if busy {
            row.append(&util::spinner());
        }
        if let BackendKind::WifiVpn { id } = &profile.kind
            && can_edit_wifi_vpn()
        {
            let edit = gtk::Button::builder()
                .child(&util::icon("edit"))
                .css_classes(["icon-button"])
                .tooltip_text(t!("Edit or delete"))
                .valign(gtk::Align::Center)
                .focus_on_click(false)
                .build();
            util::set_pointer(&edit);
            let (weak, id, name) = (Rc::downgrade(self), id.clone(), profile.name.clone());
            edit.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.set_form_mode(FormMode::WifiVpn { editing_id: Some(id.clone()) }, Some(&name));
                }
            });
            row.append(&edit);
        }
        row.append(&info_btn);
        row.append(&switch);

        let wrap = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-row-wrap"]).build();
        wrap.append(&row);
        if expanded {
            wrap.append(&self.info_card(profile, busy));
        }
        wrap
    }

    fn info_card(self: &Rc<Self>, profile: &Profile, busy: bool) -> gtk::Box {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["vpn-info-card"])
            .build();
        let grid = gtk::Grid::builder().css_classes(["vpn-info-grid"]).build();
        let details = self.svc.as_ref().map(|s| s.profile_details(profile)).unwrap_or_default();
        for (idx, (k, v)) in details.into_iter().enumerate() {
            let key = gtk::Label::builder()
                .label(k)
                .xalign(0.0)
                .valign(gtk::Align::Start)
                .css_classes(["dim", "vpn-info-key"])
                .build();
            let val = gtk::Label::builder()
                .label(&v)
                .xalign(0.0)
                .hexpand(true)
                .max_width_chars(30)
                .ellipsize(pango::EllipsizeMode::Middle)
                .tooltip_text(t!("Click to copy"))
                .css_classes(["mono", "vpn-info-val"])
                .build();
            util::set_pointer(&val);
            let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
            let (s_copy, text_copy, field_name) = (self.shell.clone(), v.replace('\n', ", "), k);
            click.connect_released(move |_, _, _, _| {
                util::spawn_argv(&["wl-copy", "--", &text_copy]);
                s_copy.osd().show("写", &t!("Copied · {}", field_name), None);
            });
            val.add_controller(click);
            grid.attach(&key, 0, idx as i32, 1, 1);
            grid.attach(&val, 1, idx as i32, 1, 1);
        }
        card.append(&grid);

        let can_del = match &profile.kind {
            BackendKind::Vless => has_program_vless(),
            BackendKind::WgQuick => has_program_wg_profile(),
            BackendKind::NmWireGuard | BackendKind::NmVpn => has_program_nmcli(),
            BackendKind::WifiVpn { .. } => can_edit_wifi_vpn(),
        };
        if can_del {
            let actions = gtk::Box::builder().css_classes(["vpn-info-actions"]).halign(gtk::Align::End).build();
            let confirming = self.confirm_delete.borrow().as_deref() == Some(profile.name.as_str());
            if confirming {
                let cancel = gtk::Button::builder().label(t!("Cancel")).css_classes(["chip"]).sensitive(!busy).build();
                util::set_pointer(&cancel);
                let weak = Rc::downgrade(self);
                cancel.connect_clicked(move |_| {
                    if let Some(view) = weak.upgrade() {
                        view.confirm_delete.replace(None);
                        view.render();
                    }
                });
                let confirm = gtk::Button::builder()
                    .label(t!("Really delete?"))
                    .css_classes(["chip", "vpn-delete", "vpn-delete-confirm"])
                    .sensitive(!busy)
                    .build();
                util::set_pointer(&confirm);
                let (weak, p) = (Rc::downgrade(self), profile.clone());
                confirm.connect_clicked(move |_| {
                    let Some(view) = weak.upgrade() else { return };
                    let Some(svc) = &view.svc else { return };
                    view.confirm_delete.replace(None);
                    view.working.set(true);
                    let w = Rc::downgrade(&view);
                    svc.delete_profile(&view.shell, &p, move |res| {
                        let Some(view) = w.upgrade() else { return };
                        view.working.set(false);
                        match res {
                            Ok(()) => {
                                view.expanded_info.replace(None);
                            }
                            Err(e) => view.show_note(&e),
                        }
                        if view.open.get() {
                            view.render();
                        }
                    });
                });
                actions.append(&cancel);
                actions.append(&confirm);
            } else {
                let del = gtk::Button::builder().label(t!("Delete")).css_classes(["chip", "vpn-delete"]).sensitive(!busy).build();
                util::set_pointer(&del);
                let (weak, pname) = (Rc::downgrade(self), profile.name.clone());
                del.connect_clicked(move |_| {
                    if let Some(view) = weak.upgrade() {
                        view.confirm_delete.replace(Some(pname.clone()));
                        view.render();
                    }
                });
                actions.append(&del);
            }
            card.append(&actions);
        }
        card
    }

    fn open_add_form(self: &Rc<Self>) {
        if self.working.get() {
            return;
        }
        let has_wifi = self.svc.as_ref().is_some_and(|s| s.state().has_wifi_vpn);
        let default_mode = if has_wifi && can_edit_wifi_vpn() {
            FormMode::WifiVpn { editing_id: None }
        } else if !has_wifi && has_program_vless() {
            FormMode::Vless
        } else if has_program_wg_profile() {
            FormMode::WireGuard
        } else {
            return;
        };
        self.set_form_mode(default_mode, None);
    }

    fn set_form_mode(self: &Rc<Self>, mode: FormMode, edit_name: Option<&str>) {
        if self.working.get() {
            return;
        }
        let f = &self.form;
        self.note.set_visible(false);
        let has_wifi = self.svc.as_ref().is_some_and(|s| s.state().has_wifi_vpn);
        let has_vless_or_wifi = (has_wifi && can_edit_wifi_vpn()) || (!has_wifi && has_program_vless());
        let has_wg = has_program_wg_profile();
        let is_editing_existing = matches!(mode, FormMode::WifiVpn { editing_id: Some(_) });

        f.type_bar.set_visible(!is_editing_existing && has_vless_or_wifi && has_wg);
        let is_wg = matches!(mode, FormMode::WireGuard);
        if is_wg {
            f.btn_wg.add_css_class("active");
            f.btn_vless.remove_css_class("active");
        } else {
            f.btn_vless.add_css_class("active");
            f.btn_wg.remove_css_class("active");
        }

        match &mode {
            FormMode::Vless => {
                f.title.set_label(t!("New VLESS profile"));
                f.name.set_placeholder_text(Some(t!("Name (for example, Germany)")));
                f.link.set_placeholder_text(Some(t!("vless://… or Xray JSON")));
                f.link.set_visible(true);
                f.wg_box.set_visible(false);
                f.delete.set_visible(false);
                f.hint.set_label(t!("Saved to ~/.config/yamato/vless (mode 600, checked with xray)"));
            }
            FormMode::WireGuard => {
                f.title.set_label(t!("New WireGuard profile"));
                f.name.set_placeholder_text(Some(t!("Interface name (up to 15 characters)")));
                f.link.set_visible(false);
                f.wg_box.set_visible(true);
                f.delete.set_visible(false);
                f.hint.set_label(t!("Paste a config or choose a .conf · the system will ask for your password"));
            }
            FormMode::WifiVpn { editing_id } => {
                f.link.set_visible(true);
                f.wg_box.set_visible(false);
                f.hint.set_label(t!("The system will ask for your password on save"));
                match (editing_id, edit_name) {
                    (Some(_), Some(n)) => {
                        f.title.set_label(&t!("Edit · {}", n));
                        f.name.set_text(n);
                        f.link.set_placeholder_text(Some(t!("New vless:// link, or leave empty")));
                        f.delete.set_visible(true);
                    }
                    _ => {
                        f.title.set_label(t!("New profile"));
                        f.link.set_placeholder_text(Some("vless://…"));
                        f.delete.set_visible(false);
                    }
                }
            }
        }
        if !is_editing_existing && self.form_mode.borrow().is_none() {
            f.name.set_text("");
            f.link.set_text("");
            f.wg_text.buffer().set_text("");
            f.wg_autostart.set_active(false);
        }
        self.form_mode.replace(Some(mode));
        f.root.set_visible(true);
        let entry = f.name.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    }

    fn pick_wg_conf(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("WireGuard (*.conf)"));
        filter.add_pattern("*.conf");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let dialog = gtk::FileDialog::builder()
            .title(t!("Choose a WireGuard config"))
            .filters(&filters)
            .default_filter(&filter)
            .build();
        self.picking_file.set(true);
        let weak = Rc::downgrade(self);
        dialog.open(gtk::Window::NONE, gio::Cancellable::NONE, move |res| {
            let Some(view) = weak.upgrade() else { return };
            view.picking_file.set(false);
            if let Ok(file) = res
                && let Some(path) = file.path()
            {
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        view.form.wg_text.buffer().set_text(&content);
                        if view.form.name.text().trim().is_empty()
                            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                        {
                            let cleaned: String = stem
                                .chars()
                                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                                .take(15)
                                .collect();
                            view.form.name.set_text(&cleaned);
                        }
                    }
                    Err(e) => view.show_note(&t!("Could not read the file: {}", e)),
                }
            }
            if !view.open.get() {
                let _ = view.shell.open_panel(NAME);
            }
        });
    }

    fn close_form(&self) {
        self.form_mode.replace(None);
        self.form.name.set_text("");
        self.form.link.set_text("");
        self.form.wg_text.buffer().set_text("");
        self.form.wg_autostart.set_active(false);
        self.form.root.set_visible(false);
    }

    fn save(self: &Rc<Self>) {
        let Some(mode) = self.form_mode.borrow().clone() else { return };
        let name = self.form.name.text().trim().to_owned();
        if name.is_empty() {
            return self.show_note(t!("Enter a name"));
        }
        match mode {
            FormMode::Vless => {
                if !(1..=56).contains(&name.len())
                    || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                {
                    return self.show_note(t!("Name: Latin letters, digits, _ and - only"));
                }
                let link = self.form.link.text().trim().to_owned();
                if link.is_empty() {
                    return self.show_note(t!("Paste a vless:// link or Xray JSON"));
                }
                if !link.starts_with("vless://") && !link.starts_with('{') {
                    return self.show_note(t!("Only vless:// links or Xray JSON are supported"));
                }
                let path = glib::user_runtime_dir().join(format!("yamato-vless-add-{}", std::process::id()));
                if let Err(e) = util::write_atomic(&path, link.as_bytes()) {
                    return self.show_note(&e.to_string());
                }
                let file_arg = path.to_string_lossy().into_owned();
                self.run_tool(vec!["yamato-vless".into(), "add".into(), name, file_arg], Some(path));
            }
            FormMode::WireGuard => {
                if !is_safe_wg_name(&name) {
                    return self.show_note(t!("WG name: 1–15 characters (Latin letters, digits, . _ -)"));
                }
                let buf = self.form.wg_text.buffer();
                let conf = buf.text(&buf.start_iter(), &buf.end_iter(), false).trim().to_owned();
                if conf.is_empty() {
                    return self.show_note(t!("Paste a WireGuard config or choose a .conf"));
                }
                let path = glib::user_runtime_dir().join(format!("yamato-wg-add-{}.conf", std::process::id()));
                if let Err(e) = util::write_atomic(&path, format!("{conf}\n").as_bytes()) {
                    return self.show_note(&e.to_string());
                }
                let file_arg = path.to_string_lossy().into_owned();
                let mut argv = vec!["yamato-wg-profile".into(), "add".into(), name, file_arg];
                if self.form.wg_autostart.is_active() {
                    argv.push("--autostart".into());
                }
                self.run_tool(argv, Some(path));
            }
            FormMode::WifiVpn { editing_id } => {
                let link = self.form.link.text().trim().to_owned();
                if editing_id.is_none() && link.is_empty() {
                    return self.show_note(t!("A new profile needs a vless:// link"));
                }
                if !link.is_empty() && !link.starts_with("vless://") {
                    return self.show_note(t!("Only vless:// links are supported"));
                }
                let file = if link.is_empty() {
                    None
                } else {
                    let path = glib::user_runtime_dir().join(format!("yamato-vpn-link-{}", std::process::id()));
                    if let Err(e) = util::write_atomic(&path, link.as_bytes()) {
                        return self.show_note(&e.to_string());
                    }
                    Some(path)
                };
                let file_arg = file.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let argv: Vec<String> = match editing_id {
                    None => vec![PROFILES_TOOL.into(), "add".into(), name, file_arg],
                    Some(id) => vec![PROFILES_TOOL.into(), "edit".into(), id, name, file_arg],
                };
                self.run_tool(argv, file);
            }
        }
    }

    fn delete_wifi_vpn_from_form(self: &Rc<Self>) {
        let Some(FormMode::WifiVpn { editing_id: Some(id) }) = self.form_mode.borrow().clone() else {
            return;
        };
        self.run_tool(vec![PROFILES_TOOL.into(), "delete".into(), id], None);
    }

    fn run_tool(self: &Rc<Self>, argv: Vec<String>, cleanup: Option<std::path::PathBuf>) {
        if self.working.replace(true) {
            return;
        }
        self.note.set_label(t!("Saving changes…"));
        self.note.set_visible(true);
        for b in [&self.form.save, &self.form.delete, &self.form.cancel, &self.form.pick_file] {
            b.set_sensitive(false);
        }
        let weak = Rc::downgrade(self);
        let argv_ref: Vec<&str> = argv.iter().map(String::as_str).collect();
        quick::run(&argv_ref, move |ok, out| {
            if let Some(path) = cleanup {
                let _ = std::fs::remove_file(path);
            }
            let Some(view) = weak.upgrade() else { return };
            view.working.set(false);
            view.note.set_visible(false);
            for b in [&view.form.save, &view.form.delete, &view.form.cancel, &view.form.pick_file] {
                b.set_sensitive(true);
            }
            if ok {
                view.close_form();
            } else {
                view.show_note(tool_error(&out));
            }
            if let Some(svc) = &view.svc {
                svc.refresh();
            }
        });
    }

    fn show_note(&self, text: &str) {
        self.note.set_label(text);
        self.note.set_visible(true);
    }
}

/// Relevant NetworkManager topology for VPN refresh: ignores Wi-Fi strength/bitrate ticks.
type NetVpnSig = (bool, Option<(String, String, String, bool)>, Vec<(String, String, String, bool)>);

pub(crate) fn net_vpn_sig(state: &super::NetState) -> NetVpnSig {
    let primary = state.primary.as_ref().map(|p| {
        (p.conn.name.clone(), p.conn.kind.clone(), p.conn.iface.clone(), p.conn.activated)
    });
    let vpn_others = state
        .others
        .iter()
        .filter(|c| matches!(c.kind.as_str(), "wireguard" | "vpn" | "tun"))
        .map(|c| (c.name.clone(), c.kind.clone(), c.iface.clone(), c.activated))
        .collect();
    (state.available, primary, vpn_others)
}

/// The last line the tool printed: sudo's own complaint when the password was
/// refused or the prompt closed, else the helper's error.
fn tool_error(out: &str) -> &str {
    let line = out.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("failed");
    line.strip_prefix("sudo: ").unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nm_wireguard_and_vpn_profiles() {
        let out = "\
Wired connection 1:802-3-ethernet:activated
office-wg:wireguard:activated
home_lan:wireguard:
home_lan:wireguard:
corp\\:east:vpn:activated
";
        let list = parse_nm_profiles(out);
        assert_eq!(list.len(), 3);
        assert_eq!((list[0].name.as_str(), list[0].active, list[0].scope), ("corp:east", true, Scope::Global));
        assert_eq!((list[1].name.as_str(), list[1].active, list[1].scope), ("office-wg", true, Scope::Local));
        assert_eq!((list[2].name.as_str(), list[2].active, list[2].scope), ("home_lan", false, Scope::Local));
    }

    #[test]
    fn vless_is_manual_global_and_distinct_from_wireguard() {
        let nm = "work:wireguard:activated\nYamato VLESS NL:tun:activated\nother:tun:activated";
        let mut profiles = parse_nm_profiles(nm);
        let files = ["DE.json", "NL.json", "work.json", "x.json.old", "../x.json", "bad name.json"];
        add_vless(&mut profiles, nm, files.into_iter().map(String::from));
        assert_eq!(profiles.len(), 3);
        assert!(profiles[0].active && profiles[0].name == "NL" && profiles[0].scope == Scope::Global);
        assert!(!profiles[1].active && profiles[1].name == "DE" && profiles[1].scope == Scope::Global);
        assert!(profiles[2].active && profiles[2].kind == BackendKind::NmWireGuard && profiles[2].scope == Scope::Local);
    }

    #[test]
    fn parses_wg_dump_and_classifies_global_vs_local() {
        let dump_out = "\
home_lan\tpriv\tpub\t42323\toff
home_lan\tpeer1\tpsk\t203.0.113.7:51820\t10.20.0.0/24\t1700000000\t1024\t2048\t25
exit_wg\tpriv\tpub\t51820\toff
exit_wg\tpeer2\t(none)\t1.2.3.4:51820\t0.0.0.0/0,::/0\t1700000005\t4096\t8192\toff
";
        let dump = parse_wg_dump(dump_out);
        assert!(!dump["home_lan"].routes_default());
        assert!(dump["exit_wg"].routes_default());
        assert_eq!(dump["home_lan"].keepalive, Some(25));
        assert_eq!(dump["exit_wg"].keepalive, None);
        assert_eq!(dump["home_lan"].endpoints, vec!["203.0.113.7:51820"]);

        let nm = "branch-wg:wireguard:activated\npure-nm:wireguard:activated\n";
        let mut profiles = parse_nm_profiles(nm);
        let units: BTreeSet<String> = ["branch-wg", "home_lan", "exit_wg", "stopped-wg"]
            .into_iter()
            .map(String::from)
            .collect();
        let live: HashSet<String> = ["branch-wg", "home_lan", "exit_wg", "pure-nm"]
            .into_iter()
            .map(String::from)
            .collect();
        let mut cache = HashMap::new();
        merge_wg_quick(&mut profiles, &units, &live, &dump, &HashSet::new(), &mut cache);

        let by_name: HashMap<&str, (&BackendKind, Scope, bool)> = profiles
            .iter()
            .map(|p| (p.name.as_str(), (&p.kind, p.scope, p.active)))
            .collect();
        assert_eq!(by_name["exit_wg"], (&BackendKind::WgQuick, Scope::Global, true));
        assert_eq!(by_name["home_lan"], (&BackendKind::WgQuick, Scope::Local, true));
        assert_eq!(by_name["branch-wg"], (&BackendKind::WgQuick, Scope::Local, true));
        assert_eq!(by_name["pure-nm"], (&BackendKind::NmWireGuard, Scope::Local, true));
        assert_eq!(by_name["stopped-wg"], (&BackendKind::WgQuick, Scope::Local, false));
    }

    #[test]
    fn bar_active_global_ignores_local_wireguard() {
        let state = VpnState {
            profiles: vec![
                Profile { name: "NL".into(), kind: BackendKind::Vless, scope: Scope::Global, active: false },
                Profile { name: "home_lan".into(), kind: BackendKind::WgQuick, scope: Scope::Local, active: true },
                Profile { name: "home_vps".into(), kind: BackendKind::WgQuick, scope: Scope::Local, active: true },
            ],
            has_wifi_vpn: false,
            wifi_vpn_active: false,
        };
        assert!(state.active_global_profiles().is_empty());
        assert_eq!(state.active_local_profiles().len(), 2);
        let tip = build_tooltip(&state.active_global_profiles(), &state.active_local_profiles());
        assert!(tip.contains("Global VPN is off"));
        assert!(tip.contains("home_lan"));
    }

    #[test]
    fn tool_error_is_the_last_line() {
        assert_eq!(tool_error("sudo: no password was provided\nsudo: a password is required\n"), "a password is required");
        assert_eq!(tool_error("wifi-vpn-profiles: unknown profile x\n\n"), "wifi-vpn-profiles: unknown profile x");
        assert_eq!(tool_error(""), "failed");
    }
}
