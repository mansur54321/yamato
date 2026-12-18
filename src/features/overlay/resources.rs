//! Overlay graphs read the same minute as the system panel.

use gtk::{glib, prelude::*};
use std::rc::Rc;

use crate::features::system::{
    Load, Stats,
    plot::{self, Metric},
};

// Keep the first three stored tab indices stable across upgrades.
pub const TABS: [(&str, &str); 5] = [("", "CPU"), ("", "RAM"), ("", "Swap"), ("", "GPU"), ("", "VRAM")];
const METRICS: [Metric; 5] = [Metric::Cpu, Metric::Ram, Metric::Swap, Metric::Gpu, Metric::Vram];

fn detail(metric: Metric, load: Load) -> String {
    let memory = |used: u64, total: u64, unit: f64| {
        if total == 0 {
            return t!("No data").to_owned();
        }
        t!("{} / {} GiB", format!("{:.1}", used as f64 / unit), format!("{:.1}", total as f64 / unit))
    };
    let m = load.mem;
    match metric {
        Metric::Cpu => String::from(t!("CPU load")),
        Metric::Gpu => load.gpu_temp.map_or_else(|| t!("Graphics card").to_owned(), |t| format!("{t:.0} °C")),
        Metric::Ram => memory(m.used, m.total, 1024. * 1024.),
        Metric::Swap if m.swap_total == 0 => t!("Swap is off").to_owned(),
        Metric::Swap => memory(m.swap_used, m.swap_total, 1024. * 1024.),
        Metric::Vram => load.vram_mib.map_or_else(|| t!("No data").to_owned(), |(u, t)| memory(u, t, 1024.)),
    }
}

pub fn page(stats: &Rc<Stats>, tab: usize) -> gtk::Widget {
    let metric = METRICS[tab];
    let value = gtk::Label::builder().xalign(0.).css_classes(["overlay-resource-value"]).build();
    let total = gtk::Label::builder().xalign(0.).hexpand(true).css_classes(["dim", "overlay-resource-total"]).build();
    let head = gtk::Box::builder().css_classes(["overlay-resource-head"]).build();
    head.append(&value);
    head.append(&total);
    head.append(&gtk::Label::builder().label(t!("60 s")).css_classes(["dim", "overlay-range"]).build());
    let graph = gtk::DrawingArea::builder().vexpand(true).hexpand(true).css_classes(["overlay-graph"]).build();
    if matches!(metric, Metric::Gpu | Metric::Vram) {
        graph.add_css_class("graphics");
    }
    let source = stats.clone();
    graph.set_draw_func(move |area, cr, w, h| {
        plot::draw(&source, area, cr, w, h, &[(metric, area.color())]);
    });
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["overlay-resource"]).build();
    root.append(&head);
    root.append(&graph);
    let (v, t, g) = (value.downgrade(), total.downgrade(), graph.downgrade());
    let show = move |load: &Load| {
        let (Some(value), Some(total), Some(graph)) = (v.upgrade(), t.upgrade(), g.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if graph.is_mapped() {
            let text = metric.percent(*load).map_or_else(|| "—".to_owned(), |n| format!("{n:.0}%"));
            value.set_label(&text);
            total.set_label(&detail(metric, *load));
            graph.queue_draw();
        }
        glib::ControlFlow::Continue
    };
    let (refresh, current) = (show.clone(), stats.clone());
    graph.connect_map(move |_| {
        refresh(&current.load());
    });
    stats.connect(show);
    root.upcast()
}
