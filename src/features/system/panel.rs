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

struct FastSample {
    up: Option<u64>,
    loadavg: String,
    cpu_mhz: Option<u64>,
    temps: Vec<(String, f64)>,
    net_bytes: (u64, u64),
    procs: Vec<Proc>,
    taken: Instant,
}

struct SlowSample {
    disks: Vec<(String, u64, u64)>,
    battery: Option<stats::BatteryHealth>,
}

struct ProcRow {
    name: gtk::Label,
    cpu: gtk::Label,
    mem: gtk::Label,
    pid: Cell<u32>,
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
    proc_rows: Vec<ProcRow>,
    sort_by_mem: Cell<bool>,
    sort_btn: gtk::Button,
    open: Cell<bool>,
    sampling: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Ticks per pid at the previous sample, and when it was taken.
    last_procs: RefCell<(HashMap<u32, u64>, Option<Instant>)>,
    last_net: Cell<Option<((u64, u64), Instant)>>,
}

pub fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new(shell));
    let panel = Panel::new(shell, "system", Placement::TopLeft, Reveal::Down, &view.root);
    let stats = shell.get::<Stats>();

    let (opened, s) = (view.clone(), stats.clone());
    panel.connect_opened(move || {
        opened.open.set(true);
        opened.last_procs.replace((HashMap::new(), None));
        opened.last_net.set(None);
        opened.slow();
        opened.fast(s.clone());
        let weak = Rc::downgrade(&opened);
        let s = s.clone();
        let id = glib::timeout_add_local(PERIOD, move || {
            let Some(view) = weak.upgrade().filter(|v| v.open.get()) else {
                return glib::ControlFlow::Break;
            };
            view.fast(s.clone());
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
    fn new(shell: &Shell) -> Self {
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
        // Pre-allocate the 6 process rows and update labels in place (0 widget churn).
        let mut proc_rows = Vec::with_capacity(TOP);
        for row in 0..TOP {
            let name = label("", &[]);
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::End);
            crate::util::set_pointer(&name);
            let cpu_lbl = label("", &["sys-value", "mono"]);
            cpu_lbl.set_xalign(1.0);
            let mem_lbl = label("", &["sys-value", "mono"]);
            mem_lbl.set_xalign(1.0);
            let pid = Cell::new(0u32);
            procs.attach(&name, 0, row as i32, 1, 1);
            procs.attach(&cpu_lbl, 1, row as i32, 1, 1);
            procs.attach(&mem_lbl, 2, row as i32, 1, 1);
            proc_rows.push(ProcRow { name, cpu: cpu_lbl, mem: mem_lbl, pid });
        }
        for r in &proc_rows {
            let pid_lbl = r.name.downgrade();
            let s = shell.clone();
            let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_PRIMARY).build();
            click.connect_released(move |_, _, _, _| {
                if let Some(lbl) = pid_lbl.upgrade()
                    && let Some(tip) = lbl.tooltip_text()
                    && let Some(pid) = tip.strip_prefix("PID ")
                {
                    crate::util::spawn_argv(&["wl-copy", "--", pid]);
                    s.osd().show("写", &format!("Copied PID {pid}"), None);
                }
            });
            r.name.add_controller(click);
        }

        let sort_btn = gtk::Button::builder()
            .label("by CPU")
            .focus_on_click(false)
            .css_classes(["chip", "sys-sort"])
            .build();
        crate::util::set_pointer(&sort_btn);
        let proc_head = gtk::Box::builder().build();
        let proc_title = label("工程 · PROCESSES", &["section-title"]);
        proc_title.set_hexpand(true);
        proc_title.set_valign(gtk::Align::Center);
        proc_head.append(&proc_title);
        proc_head.append(&sort_btn);
        let proc_section = vbox(&["panel-section"]);
        proc_section.append(&proc_head);
        proc_section.append(&procs);

        let root = vbox(&["sys-panel"]);
        root.append(&top);
        root.append(&section("負荷 · LOAD", &gauges));
        root.append(&section("温度 · TEMPERATURE", &temps));
        root.append(&section("記憶 · DISKS", &disks));
        let battery_section = section("電池 · BATTERY", &battery);
        root.append(&battery_section);
        root.append(&section("流量 · NETWORK", &net));
        root.append(&proc_section);

        let view = Self {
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
            proc_rows,
            sort_by_mem: Cell::new(false),
            sort_btn,
            open: Cell::new(false),
            sampling: Cell::new(false),
            timer: RefCell::new(None),
            last_procs: RefCell::new((HashMap::new(), None)),
            last_net: Cell::new(None),
        };
        let sort_btn = view.sort_btn.clone();
        // Wire sort toggle via button label state; `fast` reads `sort_by_mem` on next tick
        // or immediately when toggled (stored on the widget name as a lightweight flag).
        sort_btn.set_widget_name("cpu");
        sort_btn.connect_clicked(move |btn| {
            let mem = btn.widget_name() != "mem";
            btn.set_widget_name(if mem { "mem" } else { "cpu" });
            btn.set_label(if mem { "by RAM" } else { "by CPU" });
        });
        view
    }

    /// What changes slowly: read off the main thread once per opening.
    fn slow(self: &Rc<Self>) {
        self.head.set_label(&stats::hostname());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let sample = gtk::gio::spawn_blocking(|| SlowSample {
                disks: stats::disks(),
                battery: stats::battery_health(),
            })
            .await
            .ok();
            let (Some(view), Some(sample)) = (weak.upgrade(), sample) else { return };
            if !view.open.get() {
                return;
            }
            while let Some(child) = view.disks.first_child() {
                view.disks.remove(&child);
            }
            for (point, used, size) in sample.disks {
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
                view.disks.append(&row);
            }
            match sample.battery {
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
                    view.battery.set_label(&parts.join("\n"));
                    view.battery_section.set_visible(!parts.is_empty());
                }
                None => view.battery_section.set_visible(false),
            }
        });
    }

    /// Every two seconds while open, reading /proc and hwmon off the main thread.
    fn fast(self: &Rc<Self>, stats_svc: Option<Rc<Stats>>) {
        if self.sampling.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let sample = gtk::gio::spawn_blocking(|| {
                let mut temps = stats::temperatures();
                if !temps.iter().any(|(n, _)| n == "GPU")
                    && let Some(t) = stats::nvidia_temp()
                {
                    temps.push(("GPU".into(), t));
                }
                FastSample {
                    up: stats::uptime_secs(),
                    loadavg: stats::loadavg(),
                    cpu_mhz: stats::cpu_mhz(),
                    temps,
                    net_bytes: stats::net_bytes(),
                    procs: stats::processes(),
                    taken: Instant::now(),
                }
            })
            .await
            .ok();
            let Some(view) = weak.upgrade() else { return };
            view.sampling.set(false);
            let Some(sample) = sample.filter(|_| view.open.get()) else { return };

            let up = sample.up.map(uptime).unwrap_or_default();
            view.sub.set_label(&format!("{} · up {up} · load {}", stats::kernel(), sample.loadavg));

            if let Some(l) = stats_svc.as_deref().map(Stats::load) {
                let mhz = sample.cpu_mhz.map(|m| format!(" · {:.1} GHz", m as f64 / 1000.0)).unwrap_or_default();
                set_gauge(&view.cpu, l.cpu / 100.0, format!("{:.0}%{mhz}", l.cpu));
                let m = l.mem;
                set_gauge(&view.ram, pct(m.used, m.total) / 100.0, format!("{} / {}", stats::size(m.used), stats::size(m.total)));
                set_gauge(
                    &view.swap,
                    pct(m.swap_used, m.swap_total) / 100.0,
                    format!("{} / {}", stats::size(m.swap_used), stats::size(m.swap_total)),
                );
            }

            let temps: Vec<String> = sample.temps.iter().map(|(n, t)| format!("{n} {t:.0}°")).collect();
            view.temps.set_label(&if temps.is_empty() { "—".into() } else { temps.join("   ") });

            let now = sample.taken;
            let bytes_now = sample.net_bytes;
            view.net.set_label(&match view.last_net.replace(Some((bytes_now, now))) {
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

            view.sort_by_mem.set(view.sort_btn.widget_name() == "mem");
            view.render_procs(sample.procs, now);
        });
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
        if self.sort_by_mem.get() {
            rows.sort_by(|a, b| b.1.rss.cmp(&a.1.rss).then(b.0.total_cmp(&a.0)));
        } else {
            rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.rss.cmp(&a.1.rss)));
        }
        rows.truncate(TOP);
        for (slot, entry) in self.proc_rows.iter().zip(rows.iter().map(Some).chain(std::iter::repeat(None))) {
            match entry {
                Some((cpu, p)) => {
                    if slot.name.label() != p.name {
                        slot.name.set_label(&p.name);
                    }
                    if slot.pid.replace(p.pid) != p.pid {
                        slot.name.set_tooltip_text(Some(&format!("PID {}", p.pid)));
                    }
                    let cpu_s = format!("{cpu:.0}%");
                    if slot.cpu.label() != cpu_s {
                        slot.cpu.set_label(&cpu_s);
                    }
                    let mem_s = stats::size(p.rss);
                    if slot.mem.label() != mem_s {
                        slot.mem.set_label(&mem_s);
                    }
                    slot.name.set_visible(true);
                    slot.cpu.set_visible(true);
                    slot.mem.set_visible(true);
                }
                None => {
                    slot.name.set_visible(false);
                    slot.cpu.set_visible(false);
                    slot.mem.set_visible(false);
                }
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
