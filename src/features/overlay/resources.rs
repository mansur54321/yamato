//! "Resources": CPU, RAM and swap with a minute of history, one per tab.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk::{glib, prelude::*};

use crate::features::system::Stats;

/// quickshell ii's `resources.historyLength`.
const POINTS: usize = 60;

pub const TABS: [(&str, &str); 3] = [("planner_review", "CPU"), ("memory", "RAM"), ("swap_horiz", "Swap")];

/// Percent samples per tab, gathered from the shared `Stats` ticker so no second
/// timer wakes the main loop.
#[derive(Default)]
pub struct History {
    points: RefCell<[VecDeque<f64>; 3]>,
    total: RefCell<[u64; 2]>,
    changed: crate::util::Subscribers<()>,
}

impl History {
    pub fn start(stats: Rc<Stats>) -> Rc<Self> {
        let history = Rc::new(Self::default());
        let record = |history: &History, load: crate::features::system::Load| {
            let m = load.mem;
            let pct = |part: u64, whole: u64| if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 };
            {
                let mut points = history.points.borrow_mut();
                for (list, value) in points.iter_mut().zip([load.cpu, pct(m.used, m.total), pct(m.swap_used, m.swap_total)]) {
                    if list.len() == POINTS {
                        list.pop_front();
                    }
                    list.push_back(value);
                }
                *history.total.borrow_mut() = [m.total, m.swap_total];
            }
            history.changed.emit(&());
        };
        record(&history, stats.load());
        let weak = Rc::downgrade(&history);
        stats.connect(move |load| {
            let Some(history) = weak.upgrade() else { return glib::ControlFlow::Break };
            record(&history, *load);
            glib::ControlFlow::Continue
        });
        history
    }
}

/// "of 4.4 GHz", "of 31.3 GB".
fn of(tab: usize, total: [u64; 2]) -> String {
    match tab {
        0 => max_ghz().map(|g| format!("of {g:.1} GHz")).unwrap_or_default(),
        n => format!("of {:.1} GB", total[n - 1] as f64 / 1024.0 / 1024.0),
    }
}

fn max_ghz() -> Option<f64> {
    static MAX: OnceLock<Option<f64>> = OnceLock::new();
    *MAX.get_or_init(|| {
        let khz: f64 = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .ok()?
            .trim()
            .parse()
            .ok()?;
        Some(khz / 1e6)
    })
}

pub fn page(history: &Rc<History>, tab: usize) -> gtk::Widget {
    let value = gtk::Label::builder().xalign(0.0).css_classes(["overlay-resource-value"]).build();
    let total = gtk::Label::builder().xalign(0.0).valign(gtk::Align::End).css_classes(["dim", "overlay-resource-total"]).build();
    let head = gtk::Box::builder().css_classes(["overlay-resource-head"]).build();
    head.append(&value);
    head.append(&total);
    let graph = gtk::DrawingArea::builder().vexpand(true).hexpand(true).css_classes(["overlay-graph"]).build();
    let h = history.clone();
    graph.set_draw_func(move |area, cr, w, hgt| {
        let points = h.points.borrow();
        let list = &points[tab];
        if list.len() < 2 {
            return;
        }
        let (w, hgt) = (w as f64, hgt as f64);
        let step = w / (POINTS - 1) as f64;
        let at = |i: usize, v: f64| (w - (list.len() - 1 - i) as f64 * step, hgt - v.clamp(0.0, 100.0) / 100.0 * hgt);
        let color = area.color();
        cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, 0.5);
        let (x0, _) = at(0, 0.0);
        cr.move_to(x0, hgt);
        for (i, v) in list.iter().enumerate() {
            let (x, y) = at(i, *v);
            cr.line_to(x, y);
        }
        cr.line_to(w, hgt);
        cr.close_path();
        let _ = cr.fill();
        cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, 1.0);
        cr.set_line_width(2.0);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        for (i, v) in list.iter().enumerate() {
            let (x, y) = at(i, *v);
            if i == 0 { cr.move_to(x, y) } else { cr.line_to(x, y) }
        }
        let _ = cr.stroke();
    });
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["overlay-resource"]).build();
    root.append(&head);
    // Rounded corners clip the graph.
    let frame = gtk::Box::builder().overflow(gtk::Overflow::Hidden).vexpand(true).css_classes(["overlay-graph-frame"]).build();
    frame.append(&graph);
    root.append(&frame);

    let show = {
        let (h, value, total, graph) = (history.clone(), value.clone(), total.clone(), graph.clone());
        Rc::new(move || {
            let last = h.points.borrow()[tab].back().copied().unwrap_or(0.0);
            value.set_label(&format!("{last:.1}%"));
            total.set_label(&of(tab, *h.total.borrow()));
            graph.queue_draw();
        })
    };
    show();
    let s = show.clone();
    root.connect_map(move |_| s());
    let weak = root.downgrade();
    history.changed.add(move |_| {
        let Some(root) = weak.upgrade() else { return glib::ControlFlow::Break };
        if root.is_mapped() {
            show();
        }
        glib::ControlFlow::Continue
    });
    root.upcast()
}
