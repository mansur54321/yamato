//! VPN / WireGuard bar button and dropdown panel for yamato's bar: manages
//! NetworkManager WireGuard and VPN profiles (and wifi-vpn on hosts that ship it),
//! completely event-driven via the shared `Network` service (zero idle timers).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use gtk::{gdk, glib, pango, prelude::*};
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
const LIST_MAX_HEIGHT: i32 = 320;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendKind {
    NmWireGuard,
    NmVpn,
    WifiVpn { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub kind: BackendKind,
    pub active: bool,
}

impl Profile {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            BackendKind::NmWireGuard => "WireGuard",
            BackendKind::NmVpn => "VPN",
            BackendKind::WifiVpn { .. } => "wifi-vpn",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VpnState {
    pub profiles: Vec<Profile>,
    pub has_wifi_vpn: bool,
    pub wifi_vpn_active: bool,
}

impl VpnState {
    pub fn active_profiles(&self) -> Vec<&Profile> {
        self.profiles.iter().filter(|p| p.active).collect()
    }

    pub fn any_available(&self) -> bool {
        !self.profiles.is_empty() || self.has_wifi_vpn
    }
}

pub struct VpnService {
    state: RefCell<VpnState>,
    last_used: RefCell<Option<String>>,
    busy: RefCell<HashSet<String>>,
    refreshing: Cell<bool>,
    changed: Subscribers<VpnState>,
}

impl VpnService {
    fn new(shell: &Shell) -> Rc<Self> {
        let svc = Rc::new(Self {
            state: RefCell::default(),
            last_used: RefCell::default(),
            busy: RefCell::default(),
            refreshing: Cell::new(false),
            changed: Subscribers::default(),
        });
        svc.refresh();
        if let Some(net) = shell.get::<Network>() {
            let weak = Rc::downgrade(&svc);
            net.subscribe(move |_| {
                let Some(svc) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                svc.refresh();
                glib::ControlFlow::Continue
            });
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

    pub fn refresh(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            return;
        }
        let has_nmcli = glib::find_program_in_path("nmcli").is_some();
        let has_helper = Path::new(WIFI_VPN_STATUS).exists();
        if !has_nmcli && !has_helper {
            self.refreshing.set(false);
            return;
        }
        let weak = Rc::downgrade(self);
        if has_nmcli {
            quick::run(&["nmcli", "-t", "-e", "yes", "-f", "NAME,TYPE,STATE", "connection", "show"], move |ok, out| {
                let Some(svc) = weak.upgrade() else { return };
                let mut profiles = if ok { parse_nm_profiles(&out) } else { Vec::new() };
                if has_helper {
                    let w = Rc::downgrade(&svc);
                    quick::run(&[WIFI_VPN_STATUS], move |ok_h, out_h| {
                        let Some(svc) = w.upgrade() else { return };
                        svc.refreshing.set(false);
                        let mut wifi_active = false;
                        if ok_h
                            && let Ok(parsed) = serde_json::from_str::<WifiVpnReply>(&out_h)
                            && parsed.available
                        {
                            wifi_active = parsed.active;
                            for p in parsed.profiles {
                                profiles.push(Profile {
                                    name: p.name,
                                    active: parsed.active && p.id == parsed.selected_id,
                                    kind: BackendKind::WifiVpn { id: p.id },
                                });
                            }
                        }
                        svc.apply_state(VpnState { profiles, has_wifi_vpn: true, wifi_vpn_active: wifi_active });
                    });
                } else {
                    svc.refreshing.set(false);
                    svc.apply_state(VpnState { profiles, has_wifi_vpn: false, wifi_vpn_active: false });
                }
            });
        } else {
            quick::run(&[WIFI_VPN_STATUS], move |ok, out| {
                let Some(svc) = weak.upgrade() else { return };
                svc.refreshing.set(false);
                let mut profiles = Vec::new();
                let mut wifi_active = false;
                if ok
                    && let Ok(parsed) = serde_json::from_str::<WifiVpnReply>(&out)
                    && parsed.available
                {
                    wifi_active = parsed.active;
                    for p in parsed.profiles {
                        profiles.push(Profile {
                            name: p.name,
                            active: parsed.active && p.id == parsed.selected_id,
                            kind: BackendKind::WifiVpn { id: p.id },
                        });
                    }
                }
                svc.apply_state(VpnState { profiles, has_wifi_vpn: true, wifi_vpn_active: wifi_active });
            });
        }
    }

    fn apply_state(&self, next: VpnState) {
        if let Some(active) = next.profiles.iter().find(|p| p.active) {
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
        *self.last_used.borrow_mut() = Some(profile.name.clone());
        let state = self.state();
        self.changed.emit(&state);

        let name = profile.name.clone();
        let weak = Rc::downgrade(self);
        let s = shell.clone();
        let finish = move |ok: bool, out: String| {
            let Some(svc) = weak.upgrade() else { return };
            svc.busy.borrow_mut().remove(&name);
            if ok {
                s.osd().show("鍵", &format!("{name} {}", if up { "connected" } else { "disconnected" }), None);
                done(Ok(()));
            } else {
                let err = out.lines().next().unwrap_or("command failed").trim().to_owned();
                done(Err(err));
            }
            svc.refresh();
        };

        match &profile.kind {
            BackendKind::NmWireGuard | BackendKind::NmVpn => {
                let verb = if up { "up" } else { "down" };
                quick::run(&["nmcli", "connection", verb, "id", &profile.name], finish);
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

    pub fn toggle_quick(self: &Rc<Self>, shell: &Shell) {
        let state = self.state();
        if let Some(active) = state.profiles.iter().rev().find(|p| p.active) {
            self.set_profile(shell, active, false, |_| {});
            return;
        }
        let target = self
            .last_used
            .borrow()
            .as_deref()
            .and_then(|name| state.profiles.iter().find(|p| p.name == name))
            .or_else(|| state.profiles.first());
        if let Some(p) = target {
            self.set_profile(shell, p, true, |_| {});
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

/// Parses `nmcli -t -e yes -f NAME,TYPE,STATE connection show` keeping WireGuard & VPN entries.
/// Deduplicates duplicate connection names (keeping an activated one when present).
fn parse_nm_profiles(out: &str) -> Vec<Profile> {
    let mut list: Vec<Profile> = Vec::new();
    for line in out.lines() {
        let parts = split_escaped(line);
        if parts.len() < 3 {
            continue;
        }
        let kind = match parts[1].as_str() {
            "wireguard" => BackendKind::NmWireGuard,
            "vpn" => BackendKind::NmVpn,
            _ => continue,
        };
        let active = parts[2] == "activated";
        if let Some(existing) = list.iter_mut().find(|p| p.name == parts[0] && p.kind == kind) {
            existing.active |= active;
        } else {
            list.push(Profile { name: parts[0].clone(), kind, active });
        }
    }
    list.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.cmp(&b.name)));
    list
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

pub fn init(shell: &Shell) {
    let svc = VpnService::new(shell);
    shell.provide(svc.clone());
    shell.register_panel(NAME, build_panel);
    shell.register_command(
        NAME,
        "[status|up <name>|down <name>|toggle <name>|off]  manage VPN / WireGuard tunnels",
        move |shell, args| {
            let state = svc.state();
            match args {
                [] => {
                    if state.profiles.is_empty() {
                        return Ok("no VPN profiles".into());
                    }
                    let lines: Vec<String> = state
                        .profiles
                        .iter()
                        .map(|p| format!("{} [{}] {}", p.name, p.kind_label(), if p.active { "on" } else { "off" }))
                        .collect();
                    Ok(lines.join("\n"))
                }
                [cmd] if cmd == "status" => {
                    if state.profiles.is_empty() {
                        return Ok("no VPN profiles".into());
                    }
                    let lines: Vec<String> = state
                        .profiles
                        .iter()
                        .map(|p| format!("{} [{}] {}", p.name, p.kind_label(), if p.active { "on" } else { "off" }))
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
                _ => Err("usage: vpn [status|up <name>|down <name>|toggle <name>|off]".into()),
            }
        },
    );
}

/// Bar button for yamato's bar: `護` (+ active count when tunnels are up).
/// LMB opens the VPN panel; RMB quick-toggles the last/active tunnel.
pub fn vpn(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(svc) = shell.get::<VpnService>() else {
        return util::placeholder(NAME);
    };
    let glyph = gtk::Label::builder().label("鍵").css_classes(["vpn-glyph", "display"]).build();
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
            let active = state.active_profiles();
            let n = active.len();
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
            let tip = if active.is_empty() {
                "VPN: Off\nLMB: profiles · RMB: connect".to_owned()
            } else {
                let names = active.iter().map(|p| format!("• {}", p.name)).collect::<Vec<_>>().join("\n");
                format!("VPN active ({n}):\n{names}\n\nLMB: profiles · RMB: disconnect")
            };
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

struct PanelView {
    shell: Shell,
    svc: Option<Rc<VpnService>>,
    root: gtk::Box,
    subtitle: gtk::Label,
    list: gtk::Box,
    disconnect_all: gtk::Button,
    note: gtk::Label,
    open: Cell<bool>,
}

fn build_panel(shell: &Shell) -> Panel {
    let svc = shell.get::<VpnService>();
    let glyph = gtk::Label::builder().label("鍵").css_classes(["vpn-head-glyph", "display", "accent"]).build();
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
        .tooltip_text("Refresh profiles")
        .focus_on_click(false)
        .build();
    util::set_pointer(&refresh);
    let head = gtk::Box::builder().css_classes(["vpn-head"]).build();
    head.append(&glyph);
    head.append(&names);
    head.append(&refresh);

    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-list"]).build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(LIST_MAX_HEIGHT)
        .build();
    let section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["panel-section"]).build();
    section.append(&gtk::Label::builder().label("経路 · TUNNELS").xalign(0.0).css_classes(["section-title"]).build());
    section.append(&scroll);

    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["vpn-note", "urgent"]).visible(false).build();
    let disconnect_all = gtk::Button::builder()
        .label("Disconnect all")
        .css_classes(["chip", "vpn-off-all"])
        .halign(gtk::Align::End)
        .visible(false)
        .build();
    util::set_pointer(&disconnect_all);

    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["vpn-panel"]).build();
    root.append(&head);
    root.append(&section);
    root.append(&note);
    root.append(&disconnect_all);

    let view = Rc::new(PanelView {
        shell: shell.clone(),
        svc: svc.clone(),
        root,
        subtitle,
        list,
        disconnect_all: disconnect_all.clone(),
        note,
        open: Cell::new(false),
    });

    if let Some(s) = &svc {
        let s_ref = s.clone();
        refresh.connect_clicked(move |_| s_ref.refresh());
        let (s_off, sh) = (s.clone(), shell.clone());
        disconnect_all.connect_clicked(move |_| s_off.disconnect_all(&sh));
        let weak = Rc::downgrade(&view);
        s.subscribe(move |_| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            if view.open.get() {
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
    panel.connect_closed(move || closed.open.set(false));
    panel
}

impl PanelView {
    fn render(self: &Rc<Self>) {
        let state = self.svc.as_ref().map(|s| s.state()).unwrap_or_default();
        let active = state.active_profiles();
        let sub = match active.as_slice() {
            [] => "Off".into(),
            [one] => format!("Active · {}", one.name),
            many => format!("{} tunnels active", many.len()),
        };
        self.subtitle.set_label(&sub);
        self.disconnect_all.set_visible(active.len() >= 2);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        if state.profiles.is_empty() {
            self.list.append(
                &gtk::Label::builder()
                    .label("No WireGuard or VPN profiles found")
                    .xalign(0.0)
                    .css_classes(["dim"])
                    .build(),
            );
            return;
        }
        for profile in &state.profiles {
            self.list.append(&self.row(profile));
        }
    }

    fn row(self: &Rc<Self>, profile: &Profile) -> gtk::Box {
        let busy = self.svc.as_ref().is_some_and(|s| s.is_busy(&profile.name));
        let name = gtk::Label::builder()
            .label(&profile.name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(24)
            .css_classes(["vpn-row-name"])
            .build();
        let status_text = if busy {
            if profile.active { "Disconnecting…" } else { "Connecting…" }
        } else if profile.active {
            "Active"
        } else {
            "Off"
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
                    view.note.set_label(&e);
                    view.note.set_visible(true);
                }
            });
            glib::Propagation::Stop
        });

        let row = gtk::Box::builder()
            .css_classes(if profile.active { vec!["row", "vpn-row", "selected"] } else { vec!["row", "vpn-row"] })
            .build();
        row.append(&text);
        row.append(&switch);
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nm_wireguard_and_vpn_profiles() {
        let out = "\
Wired connection 1:802-3-ethernet:activated
branch-wg:wireguard:activated
home_lan:wireguard:
home_lan:wireguard:
corp\\:east:vpn:activated
";
        let list = parse_nm_profiles(out);
        assert_eq!(list.len(), 3);
        assert_eq!((list[0].name.as_str(), list[0].active), ("corp:east", true));
        assert_eq!((list[1].name.as_str(), list[1].active), ("branch-wg", true));
        assert_eq!((list[2].name.as_str(), list[2].active), ("home_lan", false));
    }
}
