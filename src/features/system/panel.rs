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

struct Gauge {
    key: gtk::Label,
    value: gtk::Label,
    meter: Meter,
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
    history: gtk::DrawingArea,
    cpu: Gauge,
    gpu: Gauge,
    vram: Gauge,
    ram: Gauge,
    swap: Gauge,
    temps: gtk::Label,
    disks: gtk::Box,
    battery: gtk::Label,
    battery_section: gtk::Box,
    net: gtk::Label,
    proc_rows: Vec<ProcRow>,
    rows: RefCell<Vec<(Option<f64>, Proc)>>,
    sort_btn: gtk::ToggleButton,
    open: Cell<bool>,
    sampling: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Ticks per pid at the previous sample, and when it was taken.
    last_procs: RefCell<(HashMap<u32, u64>, Option<Instant>)>,
    last_net: Cell<Option<((u64, u64), Instant)>>,
}

pub fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new(shell));
    let panel = Panel::new(shell, "system", Placement::TopCenter, Reveal::Down, &view.root);
    let stats = shell.get::<Stats>();
    let weak = Rc::downgrade(&view);
    view.sort_btn.connect_toggled(move |btn| {
        if let Some(view) = weak.upgrade() {
            btn.set_label(if btn.is_active() { t!("Memory ↓") } else { "CPU ↓" });
            view.render_procs();
        }
    });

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
        closed.rows.take();
        closed.last_procs.take();
        if let Some(id) = closed.timer.take() {
            id.remove();
        }
    });
    panel
}

impl View {
    fn new(shell: &Shell) -> Self {
        let head = label("", &["panel-title"]);
        let sub = label("", &["dim", "sys-uptime"]);
        sub.set_ellipsize(pango::EllipsizeMode::End);
        let title = vbox(&["sys-title"]);
        title.set_hexpand(true);
        title.append(&head);
        title.append(&sub);
        let top = gtk::Box::builder().spacing(12).css_classes(["sys-head"]).build();
        top.append(&crate::util::icon("computer"));
        top.append(&title);

        let gauges = gtk::Grid::builder().css_classes(["sys-gauges"]).build();
        let gauge = |row: i32, tag: &str| {
            let key = label(tag, &["sys-key", "dim"]);
            gauges.attach(&key, 0, row, 1, 1);
            let meter = Meter::new();
            meter.set_hexpand(true);
            meter.set_valign(gtk::Align::Center);
            gauges.attach(&meter, 1, row, 1, 1);
            let value = label("", &["sys-value", "mono"]);
            value.set_xalign(1.0);
            gauges.attach(&value, 2, row, 1, 1);
            Gauge { key, value, meter }
        };
        let (cpu, gpu, vram) = (gauge(0, "CPU"), gauge(1, "GPU"), gauge(2, "VRAM"));
        let (ram, swap) = (gauge(3, "RAM"), gauge(4, "Swap"));
        vram.key.set_tooltip_text(Some(t!("GPU memory")));
        ram.key.set_tooltip_text(Some(t!("System memory")));
        swap.key.set_tooltip_text(Some(t!("Swap space")));
        vram.meter.add_css_class("sys-gpu");
        gpu.meter.add_css_class("sys-gpu");
        cpu.key.add_css_class("sys-cpu");
        gpu.key.add_css_class("sys-gpu");
        let history = history_plot(shell, &cpu.key, &gpu.key);

        let temps = label("", &["sys-temps"]);
        temps.set_max_width_chars(37);
        temps.set_wrap(true);
        let disks = vbox(&["sys-disks"]);
        let battery = label("", &["mono"]);
        let net = label("", &["mono"]);
        top.append(&net);
        net.set_tooltip_text(Some(t!("Download and upload")));
        let procs = gtk::Grid::builder().css_classes(["sys-procs"]).build();
        for (i, title) in [t!("Application"), "CPU", t!("Memory")].iter().enumerate() {
            let name = label(title, &["sys-table-head", "dim"]);
            name.set_xalign(if i == 0 { 0. } else { 1. });
            procs.attach(&name, i as i32, 0, 1, 1);
        }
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
            procs.attach(&name, 0, row as i32 + 1, 1, 1);
            procs.attach(&cpu_lbl, 1, row as i32 + 1, 1, 1);
            procs.attach(&mem_lbl, 2, row as i32 + 1, 1, 1);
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
                    s.osd().show("写", &t!("PID {} copied", pid), None);
                }
            });
            r.name.add_controller(click);
        }

        let sort_btn = gtk::ToggleButton::builder()
            .label("CPU ↓")
            .tooltip_text(t!("Toggle sorting by CPU or memory"))
            .focus_on_click(false)
            .css_classes(["chip", "sys-sort"])
            .build();
        crate::util::set_pointer(&sort_btn);
        let proc_head = gtk::Box::builder().build();
        let proc_title = label(t!("Processes"), &["section-title"]);
        proc_title.set_hexpand(true);
        proc_title.set_valign(gtk::Align::Center);
        proc_head.append(&proc_title);
        proc_head.append(&sort_btn);
        let proc_section = vbox(&["panel-section"]);
        proc_section.append(&proc_head);
        proc_section.append(&procs);

        let root = vbox(&["sys-panel"]);
        root.append(&top);
        let left = vbox(&["sys-live"]);
        let load = section(t!("Load over the last minute"), &history);
        history.set_tooltip_text(Some(t!("CPU and GPU load from 0 to 100%")));
        load.append(&gauges);
        left.append(&load);
        left.append(&section(t!("Temperature"), &temps));
        let battery_section = section(t!("Battery"), &battery);
        left.append(&battery_section);
        let right = vbox(&["sys-tables"]);
        right.append(&proc_section);
        right.append(&section(t!("Disk usage"), &disks));
        let body = gtk::Box::builder().spacing(20).css_classes(["sys-body"]).build();
        body.append(&left);
        body.append(&gtk::Box::builder().css_classes(["separator"]).build());
        body.append(&right);
        root.append(&body);

        Self {
            root,
            head,
            sub,
            history,
            cpu,
            gpu,
            vram,
            ram,
            swap,
            temps,
            disks,
            battery,
            battery_section,
            net,
            proc_rows,
            rows: RefCell::default(),
            sort_btn,
            open: Cell::new(false),
            sampling: Cell::new(false),
            timer: RefCell::new(None),
            last_procs: RefCell::new((HashMap::new(), None)),
            last_net: Cell::new(None),
        }
    }

    /// What changes slowly: read off the main thread once per opening.
    fn slow(self: &Rc<Self>) {
        self.head.set_label(&stats::hostname());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let sample = gtk::gio::spawn_blocking(stats::slow).await.ok();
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
                meter.set_fraction(used as f64 / size.max(1) as f64);
                name.set_tooltip_text(Some(&t!("{} · {} free", point, bytes(size.saturating_sub(used)))));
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
                        parts.push(t!("Capacity {}% of design", format!("{h:.0}")));
                    }
                    if let (Some(full), Some(design)) = (b.full_wh, b.design_wh) {
                        parts.push(t!("{} of {} Wh", format!("{full:.1}"), format!("{design:.1}")));
                    }
                    if let Some(c) = b.cycles {
                        parts.push(t!("Cycle count  {}", c));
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
            let sample = gtk::gio::spawn_blocking(stats::fast).await.ok();
            let Some(view) = weak.upgrade() else { return };
            view.sampling.set(false);
            let Some(mut sample) = sample.filter(|_| view.open.get()) else { return };

            let up = sample.up.map(uptime).unwrap_or_default();
            view.sub.set_label(&t!("{}  ·  Up {}", stats::kernel(), up));
            view.sub.set_tooltip_text(Some(&t!("Load average over 1, 5 and 15 min\n{}", sample.loadavg)));

            if let Some(l) = stats_svc.as_deref().map(Stats::load) {
                view.history.queue_draw();
                let mhz = sample.cpu_mhz.map(|m| format!(" · {:.1} GHz", m as f64 / 1000.0)).unwrap_or_default();
                set_gauge(&view.cpu, l.cpu / 100.0, format!("{:.0}%{mhz}", l.cpu));
                view.gpu.key.set_visible(l.gpu.is_some());
                view.gpu.meter.set_visible(l.gpu.is_some());
                view.gpu.value.set_visible(l.gpu.is_some());
                if let Some(gpu) = l.gpu {
                    view.gpu.meter.animate_to(gpu / 100.0);
                    view.gpu.value.set_label(&format!("{gpu:.0}%"));
                }
                sample.add_gpu_temp(l.gpu_temp);
                for widget in [view.vram.key.upcast_ref::<gtk::Widget>(), view.vram.value.upcast_ref(), view.vram.meter.upcast_ref()] {
                    widget.set_visible(l.vram_mib.is_some());
                }
                if let Some((used, total)) = l.vram_mib {
                    set_gauge(&view.vram, pct(used, total) / 100.,
                        format!("{} / {}", stats::size(used * 1024), stats::size(total * 1024)));
                }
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

            view.update_procs(sample.procs, now);
        });
    }

    fn update_procs(&self, procs: Vec<Proc>, now: Instant) {
        let mut last = self.last_procs.borrow_mut();
        let elapsed = last.1.map(|t| now.duration_since(t)).unwrap_or(Duration::ZERO).as_secs_f64();
        let mut rows = self.rows.borrow_mut();
        rows.clear();
        rows.extend(procs.into_iter().map(|p| {
            let cpu = stats::process_cpu(p.ticks, last.0.get(&p.pid).copied(), elapsed);
            (cpu, p)
        }));
        last.0.clear();
        last.0.extend(rows.iter().map(|(_, p)| (p.pid, p.ticks)));
        last.1 = Some(now);
        drop(rows);
        self.render_procs();
    }

    fn render_procs(&self) {
        let by_ram = self.sort_btn.is_active();
        let mut rows = self.rows.borrow_mut();
        let cmp = |a: &(Option<f64>, Proc), b: &(Option<f64>, Proc)| {
            let mem = b.1.rss.cmp(&a.1.rss);
            let cpu = b.0.unwrap_or(-1.).total_cmp(&a.0.unwrap_or(-1.));
            (if by_ram { mem.then(cpu) } else { cpu.then(mem) }).then(a.1.pid.cmp(&b.1.pid))
        };
        // Only the first six need ordering. Keep the rest for instant re-sorting.
        let n = rows.len().min(TOP);
        if rows.len() > n {
            rows.select_nth_unstable_by(n, cmp);
        }
        rows[..n].sort_unstable_by(cmp);
        for (slot, entry) in self.proc_rows.iter().zip(rows.iter().map(Some).chain(std::iter::repeat(None))) {
            match entry {
                Some((cpu, p)) => {
                    if slot.name.label() != p.name {
                        slot.name.set_label(&p.name);
                    }
                    if slot.pid.replace(p.pid) != p.pid {
                        slot.name.set_tooltip_text(Some(&format!("PID {}", p.pid)));
                    }
                    let cpu_s = cpu.map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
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
    }
}

fn history_plot(shell: &Shell, cpu: &gtk::Label, gpu: &gtk::Label) -> gtk::DrawingArea {
    use super::plot::{self, Metric};
    let area = gtk::DrawingArea::builder().css_classes(["sys-history"]).hexpand(true).build();
    let stats = shell.get::<Stats>();
    let (cpu, gpu) = (cpu.clone(), gpu.clone());
    area.set_draw_func(move |area, cr, width, height| {
        let Some(stats) = &stats else { return };
        let series = [(Metric::Cpu, cpu.color()), (Metric::Gpu, gpu.color())];
        plot::draw(stats, area, cr, width, height, &series);
    });
    area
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
        (0, 0) => t!("{} min", m),
        (0, h) => t!("{} h {} min", h, m),
        (d, h) => t!("{} d {} h", d, h),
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
