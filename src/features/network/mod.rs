//! Network status from NetworkManager: a bar glyph with a WireGuard mark and a
//! read-only panel. Nothing here changes NetworkManager's state.

mod bars;
mod nm;
mod panel;
mod vpn;
mod wifi;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::features::system::stats;
use crate::util;
use bars::SignalBars;
pub use nm::{Link, NetState, Network, Status};
pub use vpn::vpn;
pub(super) use vpn::net_vpn_sig;

const TUNNEL_GLYPH: &str = "護";
const WIRED_GLYPH: &str = "線";

pub(super) fn link_icon(state: &NetState) -> &'static str {
    match (state.status(), state.primary.as_ref().map(|p| &p.link)) {
        (Status::Connecting, _) => "sync",
        (Status::Limited, _) => "wifi_off",
        (Status::Offline, _) => "cloud_off",
        (_, Some(Link::Wifi { .. })) => "wifi",
        _ => "language",
    }
}

pub fn init(shell: &Shell) {
    shell.provide(Network::new());
    vpn::init(shell);
    shell.register_panel("network", panel::build);
    shell.register_command("network", "show the network state (read-only)", |shell, args| {
        if !args.is_empty() {
            return Err("network is read-only; `toggle network` opens the panel".into());
        }
        let network = shell.get::<Network>().ok_or("network service is missing")?;
        Ok(report(&network.state()))
    });
}

pub fn network(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(network) = shell.get::<Network>() else {
        return util::placeholder("network");
    };
    let glyph = gtk::Label::builder().css_classes(["net-glyph"]).build();
    let bars = SignalBars::new();
    let tunnel = gtk::Label::builder().label(TUNNEL_GLYPH).css_classes(["net-wg"]).build();
    let content = gtk::Box::builder().css_classes(["net-content"]).build();
    content.append(&glyph);
    content.append(&bars);
    content.append(&tunnel);
    // Fixed-width figures, so the bar does not shift as the rates change; each
    // figure starts at its arrow.
    let figure = || gtk::Label::builder().css_classes(["net-speed", "pixel"]).xalign(0.0).build();
    let (down, up) = (figure(), figure());
    for (tag, value) in [("↓", &down), ("↑", &up)] {
        content.append(&gtk::Label::builder().label(tag).css_classes(["net-speed-tag", "dim"]).build());
        content.append(value);
    }
    let button = gtk::Button::builder()
        .css_classes(["module", "network"])
        .child(&content)
        .visible(false)
        .build();
    util::set_pointer(&button);
    bind_rates(&button, down, up);
    shell.anchor_panel("network", &button);
    // On press, like the media module: the press takes keyboard focus from the open
    // panel, which closes it before the release, so `clicked` would open it again.
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let shell = shell.clone();
    click.connect_pressed(move |_, _, _, _| {
        if let Err(e) = shell.toggle_panel("network") {
            log::warn!("network: {e}");
        }
    });
    button.add_controller(click);
    let refs = (button.downgrade(), glyph.downgrade(), bars.downgrade(), tunnel.downgrade());
    network.subscribe(move |state| {
        let (Some(button), Some(glyph), Some(bars), Some(tunnel)) =
            (refs.0.upgrade(), refs.1.upgrade(), refs.2.upgrade(), refs.3.upgrade())
        else {
            return glib::ControlFlow::Break;
        };
        update_module(&button, &glyph, &bars, &tunnel, state);
        glib::ControlFlow::Continue
    });
    button.upcast()
}

struct RateSub {
    widget: glib::WeakRef<gtk::Widget>,
    cb: Box<dyn Fn(f64, f64)>,
}

#[derive(Default)]
struct RateSampler {
    subs: RefCell<Vec<RateSub>>,
    timer: RefCell<Option<glib::SourceId>>,
    last: RefCell<Option<((u64, u64), Instant)>>,
}

impl RateSampler {
    fn sync(self: &Rc<Self>) {
        let mut subs = self.subs.borrow_mut();
        subs.retain(|s| s.widget.upgrade().is_some());
        let any_mapped = subs.iter().any(|s| s.widget.upgrade().is_some_and(|w| w.is_mapped()));
        drop(subs);
        if any_mapped {
            if self.timer.borrow().is_none() {
                *self.last.borrow_mut() = Some((stats::net_bytes(), Instant::now()));
                let weak = Rc::downgrade(self);
                let id = glib::timeout_add_seconds_local(1, move || {
                    let Some(sampler) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    sampler.tick()
                });
                *self.timer.borrow_mut() = Some(id);
            }
        } else if let Some(id) = self.timer.take() {
            id.remove();
            *self.last.borrow_mut() = None;
        }
    }

    fn tick(&self) -> glib::ControlFlow {
        let mut subs = self.subs.borrow_mut();
        subs.retain(|s| s.widget.upgrade().is_some());
        if !subs.iter().any(|s| s.widget.upgrade().is_some_and(|w| w.is_mapped())) {
            drop(subs);
            *self.timer.borrow_mut() = None;
            *self.last.borrow_mut() = None;
            return glib::ControlFlow::Break;
        }
        let now = stats::net_bytes();
        let at = Instant::now();
        let rates = self.last.borrow_mut().replace((now, at)).map(|(then, start)| {
            let seconds = at.duration_since(start).as_secs_f64().max(0.05);
            (
                now.0.saturating_sub(then.0) as f64 / seconds,
                now.1.saturating_sub(then.1) as f64 / seconds,
            )
        });
        if let Some((down, up)) = rates {
            for sub in subs.iter() {
                if sub.widget.upgrade().is_some_and(|w| w.is_mapped()) {
                    (sub.cb)(down, up);
                }
            }
        }
        glib::ControlFlow::Continue
    }
}

thread_local! {
    static RATES: Rc<RateSampler> = Rc::new(RateSampler::default());
}

/// Subscribes `widget` to the single shared 1 Hz `/proc/net/dev` sampler.
/// Stops the timer completely whenever no subscribed widget is mapped.
pub(super) fn subscribe_rates(widget: &impl IsA<gtk::Widget>, f: impl Fn(f64, f64) + 'static) {
    let sampler = RATES.with(Rc::clone);
    sampler.subs.borrow_mut().push(RateSub {
        widget: widget.as_ref().downgrade(),
        cb: Box::new(f),
    });
    let s_map = sampler.clone();
    widget.connect_map(move |_| s_map.sync());
    let s_unmap = sampler.clone();
    widget.connect_unmap(move |_| s_unmap.sync());
    sampler.sync();
}

pub(super) fn bind_rates(button: &gtk::Button, down: gtk::Label, up: gtk::Label) {
    subscribe_rates(button, move |rx_bps, tx_bps| {
        for (label, bps) in [(&down, rx_bps), (&up, tx_bps)] {
            let text = speed(bps.round() as u64);
            if label.label() != text {
                label.set_label(&text);
            }
        }
    });
}

/// Bytes per second in at most four characters: 0K … 999K, 1.0M … 9.9M, 10M … 999M, 1.0G.
fn speed(bytes: u64) -> String {
    let k = bytes as f64 / 1024.0;
    match k {
        k if k < 999.5 => format!("{k:.0}K"),
        k if k < 9.95 * 1024.0 => format!("{:.1}M", k / 1024.0),
        k if k < 999.5 * 1024.0 => format!("{:.0}M", k / 1024.0),
        k => format!("{:.1}G", k / 1024.0 / 1024.0),
    }
}

fn update_module(button: &gtk::Button, glyph: &gtk::Label, bars: &SignalBars, tunnel: &gtk::Label, state: &NetState) {
    if button.is_visible() != state.available {
        button.set_visible(state.available);
    }
    let status = state.status();
    set_class(button, "urgent", is_urgent(state));
    let link = state.primary.as_ref().map(|p| &p.link);
    let wifi = match link {
        Some(Link::Wifi { strength, .. }) if matches!(status, Status::Online | Status::Limited) => Some(*strength),
        _ => None,
    };
    let text = match (status, link) {
        (Status::Online, Some(Link::Wifi { .. })) => "",
        (Status::Online, Some(Link::Wired { .. })) => WIRED_GLYPH,
        (status, _) => status_glyph(status),
    };
    if glyph.label() != text {
        glyph.set_label(text);
    }
    if glyph.is_visible() != !text.is_empty() {
        glyph.set_visible(!text.is_empty());
    }
    set_class(glyph, "dim", status == Status::Connecting);
    if bars.is_visible() != wifi.is_some() {
        bars.set_visible(wifi.is_some());
    }
    bars.set_strength(wifi.unwrap_or(0));
    let has_tunnel = state.tunnels().next().is_some();
    if tunnel.is_visible() != has_tunnel {
        tunnel.set_visible(has_tunnel);
    }

    let (_, title, subtitle) = headline(state);
    let mut tip = vec![title];
    tip.extend(Some(subtitle).filter(|s| !s.is_empty()));
    let tunnels: Vec<&str> = state.tunnels().map(|c| c.iface.as_str()).collect();
    if !tunnels.is_empty() {
        tip.push(format!("{TUNNEL_GLYPH} WireGuard: {}", tunnels.join(", ")));
    }
    let tip = tip.join("\n");
    if button.tooltip_text().as_deref() != Some(tip.as_str()) {
        button.set_tooltip_text(Some(&tip));
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn is_urgent(state: &NetState) -> bool {
    state.available && matches!(state.status(), Status::Offline | Status::Limited)
}

fn status_glyph(status: Status) -> &'static str {
    match status {
        Status::Offline => "断",
        Status::Connecting => "接",
        Status::Limited => "限",
        Status::Online => "網",
    }
}

fn status_text(state: &NetState) -> &'static str {
    match state.status() {
        Status::Offline => t!("No connection"),
        Status::Connecting => t!("Connecting…"),
        Status::Limited if state.connectivity == 2 => t!("Sign-in required"),
        Status::Limited => t!("No internet"),
        Status::Online => t!("Online"),
    }
}

/// Glyph, title and subtitle shared by the panel header and the bar tooltip.
fn headline(state: &NetState) -> (&'static str, String, String) {
    if !state.available {
        return (status_glyph(Status::Online), t!("Network").into(), t!("No connection to NetworkManager").into());
    }
    let status = state.status();
    match &state.primary {
        Some(p) => (
            if status == Status::Online { kind_glyph(&p.conn.kind) } else { status_glyph(status) },
            p.conn.name.clone(),
            format!("{} · {}", kind_label(&p.conn.kind), status_text(state)),
        ),
        None if status == Status::Offline => (status_glyph(status), t!("No connection").into(), String::new()),
        None => (status_glyph(status), t!("Network").into(), status_text(state).into()),
    }
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "802-3-ethernet" => "Ethernet",
        "802-11-wireless" => "Wi-Fi",
        "wireguard" => "WireGuard",
        "vpn" => "VPN",
        "bridge" => "Bridge",
        "tun" => "Tunnel",
        "bond" => "Bond",
        "vlan" => "VLAN",
        "gsm" | "cdma" => t!("Mobile network"),
        other => other,
    }
}

fn kind_glyph(kind: &str) -> &'static str {
    match kind {
        "802-3-ethernet" => "lan",
        "802-11-wireless" => "wifi",
        "wireguard" | "vpn" | "tun" => "shield_lock",
        "bridge" | "bond" | "vlan" => "hub",
        "gsm" | "cdma" => "signal_cellular_alt",
        _ => "language",
    }
}

fn report(state: &NetState) -> String {
    if !state.available {
        return "NetworkManager is not available".into();
    }
    let status = match state.status() {
        Status::Offline => t!("offline"),
        Status::Connecting => "connecting",
        Status::Limited => "limited",
        Status::Online => t!("online"),
    };
    let mut lines = vec![format!(
        "status: {status} (state {}, connectivity {})",
        state.state, state.connectivity
    )];
    if let Some(p) = &state.primary {
        lines.push(format!("primary: {} ({}, {})", p.conn.name, p.conn.kind, p.conn.iface));
        for (key, values) in [("ipv4", &p.conn.ip4), ("ipv6", &p.ip6), ("dns", &p.dns)] {
            if !values.is_empty() {
                lines.push(format!("{key}: {}", values.join(" ")));
            }
        }
        if !p.gateway.is_empty() {
            lines.push(format!("gateway: {}", p.gateway));
        }
        match &p.link {
            Link::Wired { speed } => lines.push(format!("link: wired, {speed} Mb/s")),
            Link::Wifi { ssid, strength, bitrate } => {
                lines.push(format!("link: wifi {ssid}, {strength}%, {} Mb/s", bitrate / 1000))
            }
            Link::None => {}
        }
    }
    let tunnels: Vec<String> = state
        .tunnels()
        .map(|c| if c.managed { c.iface.clone() } else { format!("{} (outside NetworkManager)", c.iface) })
        .collect();
    lines.push(format!(
        "wireguard: {}",
        if tunnels.is_empty() { "none".into() } else { tunnels.join(", ") }
    ));
    for c in &state.others {
        let pending = if c.activated { "" } else { ", activating" };
        lines.push(format!("other: {} ({}, {}{pending})", c.name, c.kind, c.iface));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::speed;

    #[test]
    fn speed_fits_four_characters() {
        let k = 1024;
        for (bytes, text) in [
            (0, "0K"),
            (3 * k, "3K"),
            (999 * k, "999K"),
            (1000 * k, "1.0M"),
            (9 * k * k + k * k / 2, "9.5M"),
            (10 * k * k, "10M"),
            (999 * k * k, "999M"),
            (1024 * k * k, "1.0G"),
        ] {
            assert_eq!(speed(bytes), text);
            assert!(speed(bytes).len() <= 4);
        }
    }
}
