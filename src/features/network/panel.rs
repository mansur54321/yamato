//! The read-only "network" panel: the primary connection in detail, the other
//! active connections, and throughput sampled from /proc/net/dev while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::{gio, glib, pango, prelude::*};

use super::nm::{Conn, Link, NetState, Network};
use super::wifi::Wifi;
use super::{headline, is_urgent, kind_glyph, kind_label, set_class};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;

/// Ready servers for the main connection, besides Auto (DHCP) and the router.
const DNS_PRESETS: [(&str, &str); 5] = [
    ("Cloudflare", "1.1.1.1 1.0.0.1"),
    ("Google", "8.8.8.8 8.8.4.4"),
    ("Quad9", "9.9.9.9 149.112.112.112"),
    ("AdGuard", "94.140.14.14 94.140.15.15"),
    ("Yandex", "77.88.8.8 77.88.8.1"),
];

/// Height of the other-connections list before it scrolls (about five rows).
const OTHERS_MAX_HEIGHT: i32 = 240;

const FIELDS: [&str; 8] =
    [m!("Interface"), "IPv4", "IPv6", m!("Gateway"), "DNS", m!("Network"), m!("Signal"), m!("Speed")];

struct Sample {
    iface: String,
    rx: u64,
    tx: u64,
    at: Instant,
}

struct View {
    root: gtk::Box,
    glyph: gtk::Label,
    title: gtk::Label,
    subtitle: gtk::Label,
    details: gtk::Box,
    rows: Vec<(gtk::Label, gtk::Label)>,
    traffic: gtk::Box,
    rx: gtk::Label,
    tx: gtk::Label,
    others_section: gtk::Box,
    others: gtk::Box,
    settings: gtk::Button,
    dns: Rc<Dns>,
    wifi: Rc<Wifi>,
    open: Cell<bool>,
    iface: RefCell<String>,
    sample: RefCell<Option<Sample>>,
    timer: RefCell<Option<glib::SourceId>>,
}

pub fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new(shell));
    let panel = Panel::new(shell, "network", Placement::TopRight, Reveal::Down, &view.root);
    let network = shell.get::<Network>();

    let (opened, service) = (view.clone(), network.clone());
    panel.connect_opened(move || {
        opened.open.set(true);
        opened.render(&service.as_ref().map(|n| n.state()).unwrap_or_default());
        opened.settings.grab_focus();
        opened.dns.refresh();
        opened.wifi.refresh(false);
        opened.sample.replace(None);
        sample(&opened);
        schedule(&opened, Duration::from_millis(260));
    });
    let closed = view.clone();
    panel.connect_closed(move || {
        closed.open.set(false);
        closed.wifi.close();
        if let Some(id) = closed.timer.take() {
            id.remove();
        }
    });
    if let Some(network) = network {
        let weak = Rc::downgrade(&view);
        network.subscribe(move |state| {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if view.open.get() {
                view.render(state);
            }
            glib::ControlFlow::Continue
        });
    }
    panel
}

impl View {
    fn new(shell: &Shell) -> Self {
        let glyph = crate::util::icon("");
        glyph.add_css_class("net-head-glyph");
        glyph.set_valign(gtk::Align::Center);
        let title = label("", &["panel-title"]);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_max_width_chars(28);
        let subtitle = label("", &["dim"]);
        let names = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .build();
        names.append(&title);
        names.append(&subtitle);
        let head = gtk::Box::builder().css_classes(["net-head"]).build();
        head.append(&glyph);
        head.append(&names);

        let grid = gtk::Grid::builder().css_classes(["net-details"]).build();
        let rows: Vec<_> = FIELDS
            .iter()
            .zip(0..)
            .map(|(name, row)| {
                let name = crate::i18n::tr(name);
                let key = label(name, &["net-key", "dim"]);
                key.set_valign(gtk::Align::Start);
                // Lists go one per line; nothing wraps, so the panel sizes itself in
                // one pass instead of height-for-width. Click copies to clipboard.
                let value = label("", &["net-value", "mono"]);
                value.set_hexpand(true);
                value.set_max_width_chars(37);
                value.set_ellipsize(pango::EllipsizeMode::Middle);
                value.set_tooltip_text(Some(t!("Click to copy")));
                crate::util::set_pointer(&value);
                let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_PRIMARY).build();
                let (v_weak, s_copy, field_name) = (value.downgrade(), shell.clone(), name);
                click.connect_released(move |_, _, _, _| {
                    if let Some(lbl) = v_weak.upgrade() {
                        let text = lbl.label();
                        if !text.is_empty() {
                            crate::util::spawn_argv(&["wl-copy", "--", &text]);
                            s_copy.osd().show("写", &t!("Copied · {}", field_name), None);
                        }
                    }
                });
                value.add_controller(click);
                grid.attach(&key, 0, row, 1, 1);
                grid.attach(&value, 1, row, 1, 1);
                (key, value)
            })
            .collect();
        let details = section(t!("Connection"), &grid);

        // Mono, not pixel: the pixel font draws Cyrillic units full-width.
        let rx = label("—", &["net-rate", "mono"]);
        let tx = label("—", &["net-rate", "mono"]);
        let rates = gtk::Box::builder().homogeneous(true).css_classes(["net-traffic"]).build();
        for (glyph, value) in [("south", &rx), ("north", &tx)] {
            let pair = gtk::Box::builder().css_classes(["net-rate-pair"]).hexpand(true).build();
            pair.append(&label(glyph, &["net-rate-glyph", "icon"]));
            pair.append(value);
            rates.append(&pair);
        }
        let traffic = section(t!("Data transfer"), &rates);

        let others = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["net-conns"])
            .build();
        // Docker alone adds a bridge per network; past this height the list scrolls
        // instead of pushing the panel off the screen.
        let others_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(OTHERS_MAX_HEIGHT)
            .child(&others)
            .build();
        let others_section = section(t!("Other connections"), &others_scroll);

        let settings_content = gtk::Box::builder().css_classes(["net-settings-content"]).build();
        settings_content.append(&label("tune", &["net-settings-glyph", "accent", "icon"]));
        settings_content.append(&label(t!("Network settings"), &[]));
        let settings = gtk::Button::builder()
            .css_classes(["row", "net-settings"])
            .child(&settings_content)
            .build();
        let shell = shell.clone();
        settings.connect_clicked(move |_| {
            shell.spawn("nm-connection-editor");
            if let Err(e) = shell.close_panel("network") {
                log::warn!("network: {e}");
            }
        });

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["net-panel"])
            .build();
        root.append(&head);
        // Wi-Fi first on a laptop: picking a network is why the panel is open.
        let wifi = Wifi::new();
        root.append(&wifi.root);
        root.append(&details);
        root.append(&traffic);
        // DNS above the other connections, which run long with docker's bridges.
        let dns = Dns::new();
        root.append(&dns.root);
        root.append(&others_section);
        root.append(&settings);

        Self {
            root,
            glyph,
            title,
            subtitle,
            details,
            rows,
            traffic,
            rx,
            tx,
            others_section,
            others,
            settings,
            dns,
            wifi,
            open: Cell::new(false),
            iface: RefCell::default(),
            sample: RefCell::new(None),
            timer: RefCell::new(None),
        }
    }

    fn render(&self, state: &NetState) {
        let (_, title, subtitle) = headline(state);
        self.glyph.set_label(super::link_icon(state));
        set_class(&self.glyph, "urgent", is_urgent(state));
        self.title.set_label(&title);
        self.subtitle.set_label(&subtitle);
        self.subtitle.set_visible(!subtitle.is_empty());

        let values = state.primary.as_ref().map(|p| {
            let (ssid, signal, speed) = match &p.link {
                Link::None => (String::new(), String::new(), String::new()),
                Link::Wired { speed } => (String::new(), String::new(), link_speed(*speed)),
                Link::Wifi { ssid, strength, bitrate } => {
                    (ssid.clone(), format!("{strength}%"), link_speed(bitrate / 1000))
                }
            };
            [
                p.conn.iface.clone(),
                p.conn.ip4.join("\n"),
                p.ip6.join("\n"),
                p.gateway.clone(),
                p.dns.join("\n"),
                ssid,
                signal,
                speed,
            ]
        });
        self.details.set_visible(values.is_some());
        for ((key, value), text) in self.rows.iter().zip(values.unwrap_or_default()) {
            key.set_visible(!text.is_empty());
            value.set_visible(!text.is_empty());
            value.set_label(&text);
        }

        let gateway = state.primary.as_ref().map(|p| p.gateway.clone()).unwrap_or_default();
        self.dns.set_router(&gateway);

        let iface = state.primary.as_ref().map(|p| p.conn.iface.clone()).unwrap_or_default();
        self.traffic.set_visible(!iface.is_empty());
        *self.iface.borrow_mut() = iface;

        while let Some(child) = self.others.first_child() {
            self.others.remove(&child);
        }
        for conn in &state.others {
            self.others.append(&conn_row(conn));
        }
        self.others_section.set_visible(!state.others.is_empty());
    }
}

/// DNS of the main connection through `yamato-dns`: what resolv.conf has now, ready
/// servers, and an entry for any. A VPN or a strange network often leaves the
/// system without DNS; one click puts working servers back.
struct Dns {
    root: gtk::Box,
    now: gtk::Label,
    note: gtk::Label,
    /// (button, servers); the router's servers follow the gateway.
    chips: Vec<(gtk::Button, RefCell<String>)>,
    entry: gtk::Entry,
    /// The last status, to mark the chip in use once the router is known.
    status: RefCell<DnsStatus>,
}

#[derive(Default, Debug, PartialEq)]
struct DnsStatus {
    auto: bool,
    servers: String,
    resolv: String,
    owner: String,
}

impl Dns {
    fn new() -> Rc<Self> {
        let now = label("—", &["net-value", "mono"]);
        now.set_wrap(true);
        let note = label("", &["net-conn-detail", "dim"]);
        note.set_wrap(true);
        note.set_max_width_chars(42);
        note.set_wrap_mode(pango::WrapMode::WordChar);
        note.set_visible(false);
        let chips: Vec<_> = [(t!("Auto"), "auto"), (t!("Router"), "")]
            .into_iter()
            .chain(DNS_PRESETS)
            .map(|(name, servers)| {
                let button = gtk::Button::builder().label(name).css_classes(["chip", "net-dns-chip"]).build();
                if servers != "auto" && !servers.is_empty() {
                    button.set_tooltip_text(Some(servers));
                }
                (button, RefCell::new(servers.to_owned()))
            })
            .collect();
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(4)
            .min_children_per_line(4)
            .homogeneous(true)
            .row_spacing(6)
            .column_spacing(6)
            .css_classes(["net-dns-chips"])
            .build();
        for (button, _) in &chips {
            flow.append(button);
        }
        let entry = gtk::Entry::builder()
            .placeholder_text(t!("IP addresses separated by spaces"))
            .css_classes(["net-dns-entry"])
            .build();
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["net-dns"])
            .build();
        body.append(&now);
        body.append(&note);
        body.append(&flow);
        body.append(&entry);
        let dns = Rc::new(Self {
            root: section(t!("DNS servers"), &body),
            now,
            note,
            chips,
            entry,
            status: RefCell::default(),
        });
        for (button, servers) in &dns.chips {
            let weak = Rc::downgrade(&dns);
            let servers = servers.clone();
            button.connect_clicked(move |_| {
                if let Some(dns) = weak.upgrade() {
                    let list = servers.borrow().clone();
                    if !list.is_empty() {
                        dns.set(list.split_whitespace().map(str::to_owned).collect());
                    }
                }
            });
        }
        let weak = Rc::downgrade(&dns);
        dns.entry.connect_activate(move |entry| {
            let list: Vec<String> = entry.text().split([' ', ',', ';']).filter(|s| !s.is_empty()).map(str::to_owned).collect();
            if let (Some(dns), false) = (weak.upgrade(), list.is_empty()) {
                dns.set(list);
            }
        });
        dns
    }

    fn set_router(&self, gateway: &str) {
        let (button, servers) = &self.chips[1];
        if *servers.borrow() != gateway {
            servers.replace(gateway.to_owned());
            button.set_sensitive(!gateway.is_empty());
            button.set_tooltip_text(Some(gateway).filter(|g| !g.is_empty()));
            self.mark();
        }
    }

    fn refresh(self: &Rc<Self>) {
        if !glib::home_dir().join(".local/bin/yamato-dns").is_file() {
            self.root.set_visible(false);
            return;
        }
        self.root.set_visible(true);
        let weak = Rc::downgrade(self);
        run_dns(&["status"], move |ok, out, err| {
            let Some(dns) = weak.upgrade() else { return };
            if !ok {
                dns.show_note(err.trim(), true);
                return;
            }
            let status = parse_dns_status(&out);
            let resolv = status.resolv.split_whitespace().collect::<Vec<_>>().join(" · ");
            dns.now.set_label(if resolv.is_empty() { t!("No DNS servers set") } else { &resolv });
            set_class(&dns.now, "urgent", resolv.is_empty());
            if status.owner == "nm" {
                dns.note.set_visible(false);
            } else {
                dns.show_note(&t!("resolv.conf is managed by {}", status.owner), true);
            }
            dns.status.replace(status);
            dns.mark();
        });
    }

    /// Marks the chip in use; own servers go into the entry.
    fn mark(&self) {
        let status = self.status.borrow();
        let mut found = false;
        for (i, (button, servers)) in self.chips.iter().enumerate() {
            let on = if i == 0 {
                status.auto
            } else {
                !status.auto && !status.servers.is_empty() && *servers.borrow() == status.servers
            };
            found |= on;
            set_class(button, "active", on);
        }
        if !found && !status.auto && !self.entry.has_focus() {
            self.entry.set_text(&status.servers);
        }
    }

    fn set(self: &Rc<Self>, servers: Vec<String>) {
        let mut args = vec!["set".to_owned()];
        args.extend(servers);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let weak = Rc::downgrade(self);
        self.show_note(t!("Applying…"), false);
        run_dns(&args, move |ok, _, err| {
            let Some(dns) = weak.upgrade() else { return };
            if ok {
                dns.note.set_visible(false);
                dns.refresh();
            } else {
                dns.show_note(err.trim(), true);
            }
        });
    }

    fn show_note(&self, text: &str, urgent: bool) {
        self.note.set_label(text);
        set_class(&self.note, "urgent", urgent);
        self.note.set_visible(!text.is_empty());
    }
}

/// `yamato-dns ARGS`; `done(success, stdout, stderr)` on the main loop.
fn run_dns(args: &[&str], done: impl FnOnce(bool, String, String) + 'static) {
    let script = glib::home_dir().join(".local/bin/yamato-dns");
    let mut argv: Vec<&std::ffi::OsStr> = vec![script.as_os_str()];
    argv.extend(args.iter().map(std::ffi::OsStr::new));
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE;
    let process = match gio::Subprocess::newv(&argv, flags) {
        Ok(p) => p,
        Err(e) => return done(false, String::new(), format!("yamato-dns: {e}")),
    };
    process.clone().communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        let (out, err) = result
            .map(|(o, e)| (o.map(Into::into).unwrap_or_default(), e.map(Into::into).unwrap_or_default()))
            .unwrap_or_else(|e| (String::new(), e.to_string()));
        done(process.is_successful(), out, err);
    });
}

fn parse_dns_status(text: &str) -> DnsStatus {
    let mut status = DnsStatus::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().to_owned();
        match key {
            "mode" => status.auto = value == "auto",
            "servers" => status.servers = value,
            "resolv" => status.resolv = value,
            "owner" => status.owner = value,
            _ => {}
        }
    }
    status
}

fn conn_row(conn: &Conn) -> gtk::Box {
    let wg_quick = conn.kind == "wireguard" && super::vpn::is_wg_quick_unit(&conn.iface);
    let mut detail = vec![kind_label(&conn.kind).to_owned()];
    detail.extend([conn.iface.clone()].into_iter().chain(conn.ip4.first().cloned()).filter(|s| !s.is_empty()));
    if wg_quick {
        detail.push("wg-quick".into());
    } else if !conn.managed {
        detail.push(t!("outside NetworkManager").into());
    }
    if !conn.activated {
        detail.push("connecting…".into());
    }
    let name = label(&conn.name, &["net-conn-name"]);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_max_width_chars(36);
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    text.append(&name);
    let detail = label(&detail.join(" · "), &["net-conn-detail", "dim"]);
    detail.set_ellipsize(pango::EllipsizeMode::End);
    detail.set_max_width_chars(36);
    text.append(&detail);
    let row = gtk::Box::builder().css_classes(["net-conn"]).build();
    let symbol = crate::util::icon(kind_glyph(&conn.kind));
    symbol.add_css_class("net-conn-glyph");
    row.append(&symbol);
    row.append(&text);
    // VPN/WireGuard tunnels (both NM-managed and systemd wg-quick) can be toggled right here.
    if wg_quick || (conn.managed && matches!(conn.kind.as_str(), "vpn" | "wireguard")) {
        let toggle = gtk::Button::builder()
            .label(if conn.activated { t!("Disconnect") } else { t!("Connect") })
            .focus_on_click(false)
            .valign(gtk::Align::Center)
            .css_classes(["chip", "net-dns-chip"])
            .build();
        crate::util::set_pointer(&toggle);
        let name = conn.name.clone();
        let iface = conn.iface.clone();
        let activated = conn.activated;
        toggle.connect_clicked(move |btn| {
            if crate::util::is_test() {
                return;
            }
            btn.set_sensitive(false);
            if wg_quick {
                let verb = if activated { "stop" } else { "start" };
                let unit = format!("wg-quick@{iface}.service");
                crate::features::quick::run(&["systemctl", verb, &unit], |_, _| {});
            } else {
                let verb = if activated { "down" } else { "up" };
                crate::features::quick::run(&["nmcli", "connection", verb, "id", &name], |_, _| {});
            }
        });
        text.set_hexpand(true);
        row.append(&toggle);
    }
    row
}

fn section(title: &str, body: &impl IsA<gtk::Widget>) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section"])
        .build();
    section.append(&label(title, &["section-title"]));
    section.append(body);
    section
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(if classes.contains(&"icon") { 0.5 } else { 0. }).css_classes(classes).build()
}

fn schedule(view: &Rc<View>, delay: Duration) {
    let weak = Rc::downgrade(view);
    let id = glib::timeout_add_local_once(delay, move || {
        let Some(view) = weak.upgrade() else {
            return;
        };
        // This source has fired; only a pending one may be removed.
        view.timer.take();
        if view.open.get() {
            sample(&view);
            schedule(&view, until_next_second());
        }
    });
    if let Some(old) = view.timer.replace(Some(id)) {
        old.remove();
    }
}

/// Delay to the next second boundary, at least a quarter second after the baseline.
fn until_next_second() -> Duration {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_millis());
    let wait = 1000 - ms;
    Duration::from_millis(u64::from(if wait < 250 { wait + 1000 } else { wait }))
}

fn sample(view: &View) {
    let iface = view.iface.borrow().clone();
    let counters = if iface.is_empty() {
        None
    } else {
        std::fs::read_to_string("/proc/net/dev").ok().and_then(|text| parse_dev(&text, &iface))
    };
    let current = counters.map(|(rx, tx)| Sample { iface, rx, tx, at: Instant::now() });
    let rates = match (view.sample.borrow().as_ref(), current.as_ref()) {
        (Some(prev), Some(cur)) if prev.iface == cur.iface => {
            let secs = cur.at.duration_since(prev.at).as_secs_f64();
            (secs > 0.0).then(|| {
                (cur.rx.saturating_sub(prev.rx) as f64 / secs, cur.tx.saturating_sub(prev.tx) as f64 / secs)
            })
        }
        _ => None,
    };
    view.sample.replace(current);
    let (rx, tx) = rates.map_or_else(|| ("—".into(), "—".into()), |(rx, tx)| (rate(rx), rate(tx)));
    view.rx.set_label(&rx);
    view.tx.set_label(&tx);
}

/// Received and transmitted byte counters of `iface` from /proc/net/dev.
fn parse_dev(text: &str, iface: &str) -> Option<(u64, u64)> {
    text.lines().find_map(|line| {
        let (name, rest) = line.split_once(':')?;
        if name.trim() != iface {
            return None;
        }
        let mut fields = rest.split_whitespace();
        let rx = fields.next()?.parse().ok()?;
        let tx = fields.nth(7)?.parse().ok()?;
        Some((rx, tx))
    })
}

fn rate(bytes_per_sec: f64) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut value = bytes_per_sec.max(0.0);
    let mut unit = 0;
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit > 0 && value < 9.95 {
        format!("{} {}", decimal(value), UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn link_speed(mbit: u32) -> String {
    match mbit {
        0 => String::new(),
        1000.. if mbit.is_multiple_of(1000) => format!("{} Gbit/s", mbit / 1000),
        1000.. => format!("{} Gbit/s", decimal(f64::from(mbit) / 1000.0)),
        _ => format!("{mbit} Mbit/s"),
    }
}

/// One decimal.
fn decimal(value: f64) -> String {
    format!("{value:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = "Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000      10    0    0    0     0          0         0     1000      10    0    0    0     0       0          0
enp5s0: 123456789 1000    0    0    0     0          0        12 987654321  900    0    0    0     0       0          0
   wg0:  5000      50    0    0    0     0          0         0     7000      70    0    0    0     0       0          0
";

    #[test]
    fn proc_net_dev() {
        assert_eq!(parse_dev(DEV, "enp5s0"), Some((123_456_789, 987_654_321)));
        assert_eq!(parse_dev(DEV, "wg0"), Some((5000, 7000)));
        assert_eq!(parse_dev(DEV, "wg"), None);
        assert_eq!(parse_dev(DEV, "face |bytes"), None);
    }

    #[test]
    fn rates() {
        assert_eq!(rate(0.0), "0 B/s");
        assert_eq!(rate(512.0), "512 B/s");
        assert_eq!(rate(1536.0), "1.5 KB/s");
        assert_eq!(rate(200.0 * 1024.0), "200 KB/s");
        assert_eq!(rate(1000.0 * 1024.0), "1.0 MB/s");
        assert_eq!(rate(12.0 * 1024.0 * 1024.0), "12 MB/s");
    }

    #[test]
    fn dns_status() {
        let status = parse_dns_status("mode=manual\nservers=1.1.1.1 1.0.0.1\nresolv=1.1.1.1 1.0.0.1\nowner=nm\n");
        assert_eq!(
            status,
            DnsStatus {
                auto: false,
                servers: "1.1.1.1 1.0.0.1".into(),
                resolv: "1.1.1.1 1.0.0.1".into(),
                owner: "nm".into(),
            }
        );
        assert!(parse_dns_status("mode=auto\nservers=\n").auto);
    }

    #[test]
    fn speeds() {
        assert_eq!(link_speed(0), "");
        assert_eq!(link_speed(100), "100 Mbit/s");
        assert_eq!(link_speed(1000), "1 Gbit/s");
        assert_eq!(link_speed(2500), "2.5 Gbit/s");
    }
}
