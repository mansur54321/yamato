//! Network status from NetworkManager: a bar glyph with a WireGuard mark and a
//! read-only panel. Nothing here changes NetworkManager's state.

mod bars;
mod nm;
mod panel;
mod vpn;
mod wifi;

use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::features::system::stats;
use crate::util;
use bars::SignalBars;
pub use nm::{Link, NetState, Network, Status};
pub use vpn::vpn;

const TUNNEL_GLYPH: &str = "護";
const WIRED_GLYPH: &str = "線";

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
    let last = std::cell::Cell::new(stats::net_bytes());
    let show = move || {
        let now = stats::net_bytes();
        let then = last.replace(now);
        let d = speed(now.0.saturating_sub(then.0));
        let u = speed(now.1.saturating_sub(then.1));
        if down.label() != d {
            down.set_label(&d);
        }
        if up.label() != u {
            up.set_label(&u);
        }
    };
    show();
    let button = gtk::Button::builder()
        .css_classes(["module", "network"])
        .child(&content)
        .visible(false)
        .build();
    util::set_pointer(&button);
    let weak = button.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(btn) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if btn.is_visible() {
            show();
        }
        glib::ControlFlow::Continue
    });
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
    button.set_visible(state.available);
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
    glyph.set_label(text);
    glyph.set_visible(!text.is_empty());
    set_class(glyph, "dim", status == Status::Connecting);
    bars.set_visible(wifi.is_some());
    bars.set_strength(wifi.unwrap_or(0));
    tunnel.set_visible(state.tunnels().next().is_some());

    let (_, title, subtitle) = headline(state);
    let mut tip = vec![title];
    tip.extend(Some(subtitle).filter(|s| !s.is_empty()));
    let tunnels: Vec<&str> = state.tunnels().map(|c| c.iface.as_str()).collect();
    if !tunnels.is_empty() {
        tip.push(format!("{TUNNEL_GLYPH} WireGuard: {}", tunnels.join(", ")));
    }
    button.set_tooltip_text(Some(&tip.join("\n")));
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
        Status::Offline => "offline",
        Status::Connecting => "connecting…",
        Status::Limited if state.connectivity == 2 => "sign-in required",
        Status::Limited => "no internet access",
        Status::Online => "online",
    }
}

/// Glyph, title and subtitle shared by the panel header and the bar tooltip.
fn headline(state: &NetState) -> (&'static str, String, String) {
    if !state.available {
        return (status_glyph(Status::Online), "Network".into(), "NetworkManager unavailable".into());
    }
    let status = state.status();
    match &state.primary {
        Some(p) => (
            if status == Status::Online { kind_glyph(&p.conn.kind) } else { status_glyph(status) },
            p.conn.name.clone(),
            format!("{} · {}", kind_label(&p.conn.kind), status_text(state)),
        ),
        None if status == Status::Offline => (status_glyph(status), "Offline".into(), String::new()),
        None => (status_glyph(status), "Network".into(), status_text(state).into()),
    }
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "802-3-ethernet" => "Wired",
        "802-11-wireless" => "Wi-Fi",
        "wireguard" => "WireGuard",
        "vpn" => "VPN",
        "bridge" => "Bridge",
        "tun" => "Tunnel",
        "bond" => "Bond",
        "vlan" => "VLAN",
        "gsm" | "cdma" => "Mobile",
        other => other,
    }
}

fn kind_glyph(kind: &str) -> &'static str {
    match kind {
        "802-3-ethernet" => WIRED_GLYPH,
        "802-11-wireless" => "波",
        "wireguard" => TUNNEL_GLYPH,
        "vpn" | "tun" => "隧",
        "bridge" => "橋",
        _ => "網",
    }
}

fn report(state: &NetState) -> String {
    if !state.available {
        return "NetworkManager is not available".into();
    }
    let status = match state.status() {
        Status::Offline => "offline",
        Status::Connecting => "connecting",
        Status::Limited => "limited",
        Status::Online => "online",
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
