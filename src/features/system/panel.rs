//! The "system" panel: what the machine is doing right now. Sampled every two
//! seconds while open and not at all while closed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{glib, pango, prelude::*};

use super::stats::{self, Proc};
use super::{PERIOD, Stats, pct};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::{Meter, Reveal};

/// Rows in the process table.
const TOP: usize = 6;
/// Kernel clock ticks per second (USER_HZ), 100 on every Linux target.
const HZ: f64 = 100.0;

struct Gauge {
    value: gtk::Label,
    meter: Meter,
}

struct View {
    root: gtk::Box,
    head: gtk::Label,
    sub: gtk::Label,
    cpu: Gauge,
    ram: Gauge,
    swap: Gauge,
    temps: gtk::Label,
    disks: gtk::Box,
    battery: gtk::Label,
    battery_section: gtk::Box,
    net: gtk::Label,
    procs: gtk::Grid,
    open: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Ticks per pid at the previous sample, and when it was taken.
    last_procs: RefCell<(HashMap<u32, u64>, Option<Instant>)>,
    last_net: Cell<Option<((u64, u64), Instant)>>,
}

pub fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new());
    let panel = Panel::new(shell, "system", Placement::TopLeft, Reveal::Down, &view.root);
    let stats = shell.get::<Stats>();

    let (opened, s) = (view.clone(), stats.clone());
    panel.connect_opened(move || {
        opened.open.set(true);
        opened.last_procs.replace((HashMap::new(), None));
        opened.last_net.set(None);
        opened.slow();
        opened.fast(s.as_deref());
        let weak = Rc::downgrade(&opened);
        let s = s.clone();
        let id = glib::timeout_add_local(PERIOD, move || {
            let Some(view) = weak.upgrade().filter(|v| v.open.get()) else {
                return glib::ControlFlow::Break;
            };
            view.fast(s.as_deref());
            glib::ControlFlow::Continue
        });
        if let Some(old) = opened.timer.replace(Some(id)) {
            old.remove();
        }
    });
    let closed = view.clone();
    panel.connect_closed(move || {
        closed.open.set(false);
        if let Some(id) = closed.timer.take() {
            id.remove();
        }
    });
    panel
}

impl View {
    fn new() -> Self {
        let head = label("", &["panel-title"]);
        let sub = label("", &["dim", "mono"]);
        let top = vbox(&["sys-head"]);
        top.append(&head);
        top.append(&sub);

        let gauges = gtk::Grid::builder().css_classes(["sys-gauges"]).build();
        let gauge = |row: i32, tag: &str| {
            gauges.attach(&label(tag, &["sys-key", "dim"]), 0, row, 1, 1);
            let meter = Meter::new();
            meter.set_hexpand(true);
            meter.set_valign(gtk::Align::Center);
            gauges.attach(&meter, 1, row, 1, 1);
            let value = label("", &["sys-value", "mono"]);
            value.set_xalign(1.0);
            gauges.attach(&value, 2, row, 1, 1);
            Gauge { value, meter }
        };
        let (cpu, ram, swap) = (gauge(0, "CPU"), gauge(1, "RAM"), gauge(2, "SWP"));

        let temps = label("", &["mono"]);
        let disks = vbox(&["sys-disks"]);
        let battery = label("", &["mono"]);
        let net = label("", &["mono"]);
        let procs = gtk::Grid::builder().css_classes(["sys-procs"]).build();

        let root = vbox(&["sys-panel"]);
        root.append(&top);
        root.append(&section("負荷 · LOAD", &gauges));
        root.append(&section("温度 · TEMPERATURE", &temps));
        root.append(&section("記憶 · DISKS", &disks));
        let battery_section = section("電池 · BATTERY", &battery);
        root.append(&battery_section);
        root.append(&section("流量 · NETWORK", &net));
        root.append(&section("工程 · PROCESSES", &procs));

        Self {
            root,
            head,
            sub,
            cpu,
            ram,
            swap,
            temps,
            disks,
            battery,
            battery_section,
            net,
            procs,
            open: Cell::new(false),
            timer: RefCell::new(None),
            last_procs: RefCell::new((HashMap::new(), None)),
            last_net: Cell::new(None),
        }
    }

    /// What changes slowly: read once per opening.
    fn slow(&self) {
        self.head.set_label(&stats::hostname());
        while let Some(child) = self.disks.first_child() {
            self.disks.remove(&child);
        }
        for (point, used, size) in stats::disks() {
            let row = gtk::Box::builder().css_classes(["sys-disk"]).build();
            let name = label(&point, &["sys-key"]);
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            name.set_max_width_chars(14);
            row.append(&name);
            let meter = Meter::new();
            meter.set_hexpand(true);
            meter.set_valign(gtk::Align::Center);
            meter.set_fraction(used as f64 / size as f64);
            row.append(&meter);
            let value = label(&format!("{} / {}", bytes(used), bytes(size)), &["sys-value", "mono"]);
            value.set_xalign(1.0);
            row.append(&value);
            self.disks.append(&row);
        }
        match stats::battery_health() {
            Some(b) => {
                let mut parts = Vec::new();
                if let Some(h) = b.health {
                    parts.push(format!("wear: {h:.0}% of design capacity"));
                }
                if let (Some(full), Some(design)) = (b.full_wh, b.design_wh) {
                    parts.push(format!("{full:.1} of {design:.1} Wh"));
                }
                if let Some(c) = b.cycles {
                    parts.push(format!("{c} cycles"));
                }
                self.battery.set_label(&parts.join("\n"));
                self.battery_section.set_visible(!parts.is_empty());
            }
            None => self.battery_section.set_visible(false),
        }
    }

    /// Every two seconds while open.
    fn fast(&self, stats: Option<&Stats>) {
        let up = stats::uptime_secs().map(uptime).unwrap_or_default();
        self.sub.set_label(&format!("{} · up {up} · load {}", stats::kernel(), stats::loadavg()));

        if let Some(l) = stats.map(Stats::load) {
            let mhz = stats::cpu_mhz().map(|m| format!(" · {:.1} GHz", m as f64 / 1000.0)).unwrap_or_default();
            set_gauge(&self.cpu, l.cpu / 100.0, format!("{:.0}%{mhz}", l.cpu));
            let m = l.mem;
            set_gauge(&self.ram, pct(m.used, m.total) / 100.0, format!("{} / {}", stats::size(m.used), stats::size(m.total)));
            set_gauge(
                &self.swap,
                pct(m.swap_used, m.swap_total) / 100.0,
                format!("{} / {}", stats::size(m.swap_used), stats::size(m.swap_total)),
            );
        }

        let temps: Vec<String> = stats::temperatures().iter().map(|(n, t)| format!("{n} {t:.0}°")).collect();
        self.temps.set_label(&if temps.is_empty() { "—".into() } else { temps.join("   ") });

        let now = Instant::now();
        let bytes_now = stats::net_bytes();
        self.net.set_label(&match self.last_net.replace(Some((bytes_now, now))) {
            Some(((rx, tx), then)) => {
                let secs = now.duration_since(then).as_secs_f64().max(0.1);
                format!(
                    "↓ {}   ↑ {}",
                    stats::rate(bytes_now.0.saturating_sub(rx) as f64 / secs),
                    stats::rate(bytes_now.1.saturating_sub(tx) as f64 / secs)
                )
            }
            None => "↓ —   ↑ —".into(),
        });

        self.render_procs(stats::processes(), now);
    }

    fn render_procs(&self, procs: Vec<Proc>, now: Instant) {
        let mut last = self.last_procs.borrow_mut();
        let elapsed = last.1.map(|t| now.duration_since(t)).unwrap_or(Duration::ZERO).as_secs_f64();
        let mut rows: Vec<(f64, &Proc)> = procs
            .iter()
            .map(|p| {
                let before = last.0.get(&p.pid).copied().unwrap_or(p.ticks);
                let cpu = if elapsed > 0.0 { p.ticks.saturating_sub(before) as f64 / HZ / elapsed * 100.0 } else { 0.0 };
                (cpu, p)
            })
            .collect();
        // By CPU once there is a previous sample, by memory on the first.
        rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.rss.cmp(&a.1.rss)));
        rows.truncate(TOP);
        while let Some(child) = self.procs.first_child() {
            self.procs.remove(&child);
        }
        for (row, (cpu, p)) in rows.iter().enumerate() {
            let row = row as i32;
            let name = label(&p.name, &[]);
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::End);
            self.procs.attach(&name, 0, row, 1, 1);
            for (col, text) in [(1, format!("{cpu:.0}%")), (2, stats::size(p.rss))] {
                let cell = label(&text, &["sys-value", "mono"]);
                cell.set_xalign(1.0);
                self.procs.attach(&cell, col, row, 1, 1);
            }
        }
        *last = (procs.iter().map(|p| (p.pid, p.ticks)).collect(), Some(now));
    }
}

fn set_gauge(g: &Gauge, fraction: f64, text: String) {
    g.meter.animate_to(fraction);
    g.value.set_label(&text);
    if fraction >= 0.9 {
        g.value.add_css_class("urgent");
    } else {
        g.value.remove_css_class("urgent");
    }
}

/// "3 d 4 h", "4 h 12 min", "12 min".
fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, h) => format!("{h} h {m} min"),
        (d, h) => format!("{d} d {h} h"),
    }
}

fn bytes(n: u64) -> String {
    let gib = n as f64 / (1u64 << 30) as f64;
    match gib {
        g if g >= 1000.0 => format!("{:.1}T", g / 1024.0),
        g if g >= 1.0 => format!("{g:.0}G"),
        g => format!("{:.0}M", g * 1024.0),
    }
}

fn vbox(classes: &[&str]) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(classes).build()
}

fn section(title: &str, body: &impl IsA<gtk::Widget>) -> gtk::Box {
    let section = vbox(&["panel-section"]);
    section.append(&label(title, &["section-title"]));
    section.append(body);
    section
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(classes).build()
}

#[cfg(test)]
mod tests {
    use super::bytes;

    #[test]
    fn small_disks_in_megabytes() {
        assert_eq!(bytes(511 << 20), "511M");
        assert_eq!(bytes(229 << 30), "229G");
        assert_eq!(bytes(1900 << 30), "1.9T");
    }
}
