//! The read-only "network" panel: the primary connection in detail, the other
//! active connections, and throughput sampled from /proc/net/dev while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::{glib, pango, prelude::*};

use super::nm::{Conn, Link, NetState, Network};
use super::{headline, is_urgent, kind_glyph, kind_label, set_class};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;

const FIELDS: [&str; 8] = ["Interface", "IPv4", "IPv6", "Gateway", "DNS", "Network", "Signal", "Speed"];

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
        opened.sample.replace(None);
        sample(&opened);
        schedule(&opened);
    });
    let closed = view.clone();
    panel.connect_closed(move || {
        closed.open.set(false);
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
        let glyph = label("", &["net-head-glyph", "display"]);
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
                let key = label(name, &["net-key", "dim"]);
                key.set_valign(gtk::Align::Start);
                // Lists go one per line; nothing wraps, so the panel sizes itself in
                // one pass instead of height-for-width.
                let value = label("", &["net-value", "mono"]);
                value.set_hexpand(true);
                grid.attach(&key, 0, row, 1, 1);
                grid.attach(&value, 1, row, 1, 1);
                (key, value)
            })
            .collect();
        let details = section("接続 · CONNECTION", &grid);

        // Mono, not pixel: the pixel font draws Cyrillic units full-width.
        let rx = label("—", &["net-rate", "mono"]);
        let tx = label("—", &["net-rate", "mono"]);
        let rates = gtk::Box::builder().css_classes(["net-traffic"]).build();
        for (glyph, value) in [("受", &rx), ("送", &tx)] {
            let pair = gtk::Box::builder().css_classes(["net-rate-pair"]).hexpand(true).build();
            pair.append(&label(glyph, &["net-rate-glyph", "dim"]));
            pair.append(value);
            rates.append(&pair);
        }
        let traffic = section("流量 · TRAFFIC", &rates);

        let others = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["net-conns"])
            .build();
        let others_section = section("他 · OTHERS", &others);

        let settings_content = gtk::Box::builder().css_classes(["net-settings-content"]).build();
        settings_content.append(&label("設", &["net-settings-glyph", "accent"]));
        settings_content.append(&label("Network settings", &[]));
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
        root.append(&details);
        root.append(&traffic);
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
            open: Cell::new(false),
            iface: RefCell::default(),
            sample: RefCell::new(None),
            timer: RefCell::new(None),
        }
    }

    fn render(&self, state: &NetState) {
        let (glyph, title, subtitle) = headline(state);
        self.glyph.set_label(glyph);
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

fn conn_row(conn: &Conn) -> gtk::Box {
    let mut detail = vec![kind_label(&conn.kind).to_owned()];
    detail.extend([conn.iface.clone()].into_iter().chain(conn.ip4.first().cloned()).filter(|s| !s.is_empty()));
    if !conn.managed {
        detail.push("outside NetworkManager".into());
    }
    if !conn.activated {
        detail.push("connecting…".into());
    }
    let name = label(&conn.name, &["net-conn-name"]);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_max_width_chars(36);
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    text.append(&name);
    text.append(&label(&detail.join(" · "), &["net-conn-detail", "dim"]));
    let row = gtk::Box::builder().css_classes(["net-conn"]).build();
    row.append(&label(kind_glyph(&conn.kind), &["net-conn-glyph"]));
    row.append(&text);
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
    gtk::Label::builder().label(text).xalign(0.0).css_classes(classes).build()
}

fn schedule(view: &Rc<View>) {
    let weak = Rc::downgrade(view);
    let id = glib::timeout_add_local_once(until_next_second(), move || {
        let Some(view) = weak.upgrade() else {
            return;
        };
        // This source has fired; only a pending one may be removed.
        view.timer.take();
        if view.open.get() {
            sample(&view);
            schedule(&view);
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
    fn speeds() {
        assert_eq!(link_speed(0), "");
        assert_eq!(link_speed(100), "100 Mbit/s");
        assert_eq!(link_speed(1000), "1 Gbit/s");
        assert_eq!(link_speed(2500), "2.5 Gbit/s");
    }
}
