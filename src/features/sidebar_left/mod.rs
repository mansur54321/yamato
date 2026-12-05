//! quickshell ii's left sidebar, with a system monitor in place of the booru tab
//! (the user's ii has AI chat and the translator turned off, so Anime was its only
//! tab). Sampled every two seconds while open and not at all while closed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{glib, pango, prelude::*};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features::system::{Stats, stats};
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::{Meter, Reveal};

const PERIOD: Duration = Duration::from_secs(2);
/// Rows in the process table.
const TOP: usize = 8;
/// Kernel clock ticks per second (USER_HZ), 100 on every Linux target.
const HZ: f64 = 100.0;
/// Ring side in pixels.
const RING: i32 = 84;

pub fn init(shell: &Shell) {
    shell.register_panel("sidebar_left", build);
}

/// A circular gauge as in ii's resource indicators: a track and an arc, both in
/// the CSS `color` of the drawing area, the track faded.
struct Ring {
    area: gtk::DrawingArea,
    fraction: Rc<Cell<f64>>,
    anim: Anim,
    value: gtk::Label,
    detail: gtk::Label,
}

impl Ring {
    fn new(icon: &str, caption: &str) -> (Self, gtk::Box) {
        let fraction = Rc::new(Cell::new(0.0_f64));
        let area = gtk::DrawingArea::builder()
            .content_width(RING)
            .content_height(RING)
            .css_classes(["sbl-ring"])
            .build();
        let f = fraction.clone();
        area.set_draw_func(move |area, cr, w, h| {
            let c = area.color();
            let line = 7.0;
            let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
            let r = (w.min(h) as f64 - line) / 2.0;
            cr.set_line_width(line);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.2);
            cr.arc(cx, cy, r, 0.0, 2.0 * PI);
            let _ = cr.stroke();
            let v = f.get().clamp(0.0, 1.0);
            if v > 0.0 {
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
                cr.arc(cx, cy, r, -PI / 2.0, -PI / 2.0 + 2.0 * PI * v);
                let _ = cr.stroke();
            }
        });
        let anim = Anim::new(&area, 0.0, Motion::Calm).with_epsilon(0.002);
        let (a_weak, f_anim) = (area.downgrade(), fraction.clone());
        anim.connect_update(move |v| {
            f_anim.set(v);
            if let Some(area) = a_weak.upgrade() {
                area.queue_draw();
            }
        });
        let inner = vbox(&["sbl-ring-inner"]);
        inner.set_halign(gtk::Align::Center);
        inner.set_valign(gtk::Align::Center);
        inner.append(&util::icon(icon));
        let value = label("", &["sbl-ring-value"]);
        value.set_xalign(0.5);
        inner.append(&value);
        let overlay = gtk::Overlay::builder().child(&area).halign(gtk::Align::Center).build();
        overlay.add_overlay(&inner);

        let detail = label("", &["sbl-ring-detail"]);
        detail.set_xalign(0.5);
        let column = vbox(&["sbl-ring-box"]);
        column.set_hexpand(true);
        column.append(&overlay);
        let name = label(caption, &["sbl-ring-caption"]);
        name.set_xalign(0.5);
        column.append(&name);
        column.append(&detail);
        (Self { area, fraction, anim, value, detail }, column)
    }

    fn set(&self, fraction: f64, detail: String) {
        let fraction = fraction.clamp(0.0, 1.0);
        if (self.anim.target() - fraction).abs() > 0.002 {
            self.anim.animate_to(fraction);
        } else {
            self.fraction.set(fraction);
        }
        self.value.set_label(&format!("{:.0}%", fraction * 100.0));
        self.detail.set_label(&detail);
        if fraction >= 0.9 {
            self.area.add_css_class("urgent");
        } else {
            self.area.remove_css_class("urgent");
        }
    }
}

struct View {
    root: gtk::Box,
    host: gtk::Label,
    sub: gtk::Label,
    cpu: Ring,
    ram: Ring,
    swap: Ring,
    temps: gtk::FlowBox,
    disks: gtk::Box,
    battery: gtk::Label,
    battery_section: gtk::Box,
    down: gtk::Label,
    up: gtk::Label,
    procs: gtk::Grid,
    open: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Ticks per pid at the previous sample, and when it was taken.
    last_procs: RefCell<(HashMap<u32, u64>, Option<Instant>)>,
    last_net: Cell<Option<((u64, u64), Instant)>>,
}

fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new());
    let panel = Panel::new(shell, "sidebar_left", Placement::Left, Reveal::Left, &view.root);
    // Full height: a non-resizable window keeps its natural height instead of the
    // one the compositor gives the top+bottom anchored surface.
    panel.window().set_resizable(true);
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
        // ii's Toolbar with a ToolbarTabBar: one tab, current.
        let tab = gtk::Box::builder().css_classes(["ii-tab", "current"]).build();
        tab.append(&util::icon("monitoring"));
        tab.append(&label("System", &["ii-tab-label"]));
        let toolbar = gtk::Box::builder().css_classes(["ii-toolbar"]).halign(gtk::Align::Center).build();
        toolbar.append(&tab);

        let host = label("", &["sbl-host"]);
        let sub = label("", &["sbl-sub"]);
        sub.set_wrap(true);

        let rings = gtk::Box::builder().css_classes(["sbl-rings"]).homogeneous(true).build();
        let (cpu, b) = Ring::new("planner_review", "CPU");
        rings.append(&b);
        let (ram, b) = Ring::new("memory", "Memory");
        rings.append(&b);
        let (swap, b) = Ring::new("swap_horiz", "Swap");
        rings.append(&b);

        let temps = gtk::FlowBox::builder()
            .css_classes(["sbl-temps"])
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(4)
            .homogeneous(true)
            .row_spacing(6)
            .column_spacing(6)
            .build();
        let disks = vbox(&["sbl-disks"]);
        let battery = label("", &["sbl-text"]);
        battery.set_wrap(true);

        let net = gtk::Box::builder().css_classes(["sbl-net"]).homogeneous(true).build();
        let rate = |icon: &str| {
            let b = gtk::Box::builder().css_classes(["sbl-chip"]).build();
            b.append(&util::icon(icon));
            let l = label("—", &["sbl-mono"]);
            b.append(&l);
            net.append(&b);
            l
        };
        let (down, up) = (rate("download"), rate("upload"));
        let procs = gtk::Grid::builder().css_classes(["sbl-procs"]).row_spacing(4).column_spacing(14).build();

        let body = vbox(&["sbl-body"]);
        body.append(&host);
        body.append(&sub);
        body.append(&rings);
        body.append(&section("thermostat", "Temperatures", &temps));
        body.append(&section("hard_drive", "Storage", &disks));
        let battery_section = section("battery_profile", "Battery health", &battery);
        body.append(&battery_section);
        body.append(&section("lan", "Network", &net));
        body.append(&section("browse_activity", "Processes", &procs));

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&body)
            .build();
        let page = vbox(&["sbl-page"]);
        page.set_vexpand(true);
        page.append(&scroller);

        let root = vbox(&["sbl-root"]);
        root.set_vexpand(true);
        root.append(&toolbar);
        root.append(&page);

        Self {
            root,
            host,
            sub,
            cpu,
            ram,
            swap,
            temps,
            disks,
            battery,
            battery_section,
            down,
            up,
            procs,
            open: Cell::new(false),
            timer: RefCell::new(None),
            last_procs: RefCell::new((HashMap::new(), None)),
            last_net: Cell::new(None),
        }
    }

    /// What changes slowly: read once per opening.
    fn slow(&self) {
        self.host.set_label(&stats::hostname());
        while let Some(child) = self.disks.first_child() {
            self.disks.remove(&child);
        }
        for (point, used, size) in stats::disks() {
            let top = gtk::Box::builder().css_classes(["sbl-disk-head"]).build();
            let name = label(&point, &["sbl-key"]);
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            top.append(&name);
            let value = label(&format!("{} / {}", bytes(used), bytes(size)), &["sbl-mono", "sbl-dim"]);
            top.append(&value);
            let meter = Meter::new();
            meter.set_fraction(used as f64 / size.max(1) as f64);
            let row = vbox(&["sbl-disk"]);
            row.append(&top);
            row.append(&meter);
            self.disks.append(&row);
        }
        match stats::battery_health() {
            Some(b) => {
                let mut parts = Vec::new();
                if let Some(h) = b.health {
                    parts.push(format!("{h:.0}% of design capacity"));
                }
                if let (Some(full), Some(design)) = (b.full_wh, b.design_wh) {
                    parts.push(format!("{full:.1} / {design:.1} Wh"));
                }
                if let Some(c) = b.cycles {
                    parts.push(format!("{c} cycles"));
                }
                self.battery.set_label(&parts.join(" · "));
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
            let mhz = stats::cpu_mhz().map(|m| format!("{:.1} GHz", m as f64 / 1000.0)).unwrap_or_default();
            self.cpu.set(l.cpu / 100.0, mhz);
            let m = l.mem;
            self.ram.set(ratio(m.used, m.total), format!("{} / {}", stats::size(m.used), stats::size(m.total)));
            self.swap.set(
                ratio(m.swap_used, m.swap_total),
                format!("{} / {}", stats::size(m.swap_used), stats::size(m.swap_total)),
            );
        }

        while let Some(child) = self.temps.first_child() {
            self.temps.remove(&child);
        }
        let temps = stats::temperatures();
        if temps.is_empty() {
            self.temps.append(&label("—", &["sbl-dim"]));
        }
        for (name, t) in temps {
            let chip = vbox(&["sbl-temp"]);
            let value = label(&format!("{t:.0}°"), &["sbl-temp-value"]);
            value.set_xalign(0.5);
            if t >= 85.0 {
                value.add_css_class("urgent");
            }
            chip.append(&value);
            let n = label(&name, &["sbl-dim"]);
            n.set_xalign(0.5);
            n.set_ellipsize(pango::EllipsizeMode::End);
            chip.append(&n);
            self.temps.append(&chip);
        }

        let now = Instant::now();
        let bytes_now = stats::net_bytes();
        match self.last_net.replace(Some((bytes_now, now))) {
            Some(((rx, tx), then)) => {
                let secs = now.duration_since(then).as_secs_f64().max(0.1);
                self.down.set_label(&stats::rate(bytes_now.0.saturating_sub(rx) as f64 / secs));
                self.up.set_label(&stats::rate(bytes_now.1.saturating_sub(tx) as f64 / secs));
            }
            None => {
                self.down.set_label("—");
                self.up.set_label("—");
            }
        }

        self.render_procs(stats::processes(), now);
    }

    fn render_procs(&self, procs: Vec<stats::Proc>, now: Instant) {
        let mut last = self.last_procs.borrow_mut();
        let elapsed = last.1.map(|t| now.duration_since(t)).unwrap_or(Duration::ZERO).as_secs_f64();
        let mut rows: Vec<(f64, &stats::Proc)> = procs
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
                let cell = label(&text, &["sbl-mono", "sbl-dim"]);
                cell.set_xalign(1.0);
                self.procs.attach(&cell, col, row, 1, 1);
            }
        }
        *last = (procs.iter().map(|p| (p.pid, p.ticks)).collect(), Some(now));
    }
}

fn ratio(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 / whole as f64 }
}

/// "3d 4h", "4h 12m", "12m".
fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    match (d, h) {
        (0, 0) => format!("{m}m"),
        (0, h) => format!("{h}h {m}m"),
        (d, h) => format!("{d}d {h}h"),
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

/// A section title with its icon, as ii titles its sidebar groups.
fn section(icon: &str, title: &str, body: &impl IsA<gtk::Widget>) -> gtk::Box {
    let head = gtk::Box::builder().css_classes(["sbl-section-title"]).build();
    head.append(&util::icon(icon));
    head.append(&label(title, &[]));
    let section = vbox(&["sbl-section"]);
    section.append(&head);
    section.append(body);
    section
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(classes).build()
}

#[cfg(test)]
mod tests {
    use super::{ratio, uptime};

    #[test]
    fn uptime_is_short() {
        assert_eq!(uptime(59 * 60), "59m");
        assert_eq!(uptime(3 * 3600 + 120), "3h 2m");
        assert_eq!(uptime(2 * 86_400 + 5 * 3600), "2d 5h");
    }

    #[test]
    fn empty_swap_is_zero() {
        assert_eq!(ratio(0, 0), 0.0);
        assert_eq!(ratio(1, 4), 0.25);
    }
}
