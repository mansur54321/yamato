//! CPU, GPU, memory and swap in the bar, sampled every two seconds, and the "system"
//! panel: temperatures, disks, battery health, network rate and the busiest
//! processes, sampled only while it is open.

mod panel;
pub(super) mod plot;
pub mod stats;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::util::{self, Subscribers};
use stats::Memory;

const PERIOD: Duration = Duration::from_secs(2);
const WINDOW: Duration = Duration::from_secs(60);
/// Above these the bar figure turns urgent.
const CPU_HOT: f64 = 90.0;
const MEM_HOT: f64 = 90.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub cpu: f64,
    /// Percent of the GPU in use; None where nothing says it (stats::Gpu).
    pub gpu: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub vram_mib: Option<(u64, u64)>,
    pub mem: Memory,
}

pub struct Stats {
    load: Cell<Load>,
    history: RefCell<VecDeque<(Instant, Load)>>,
    last_cpu: Cell<Option<(u64, u64)>>,
    gpu: stats::Gpu,
    changed: Subscribers<Load>,
}

impl Stats {
    fn new() -> Rc<Self> {
        let stats = Rc::new(Self {
            load: Cell::default(),
            history: RefCell::default(),
            last_cpu: Cell::new(None),
            gpu: stats::Gpu::find(),
            changed: Subscribers::default(),
        });
        stats.sample();
        let weak = Rc::downgrade(&stats);
        glib::timeout_add_local(PERIOD, move || match weak.upgrade() {
            Some(stats) => {
                stats.sample();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        stats
    }

    fn sample(&self) {
        let mut load = self.load.get();
        let baseline = self.last_cpu.get().is_none();
        if let Some(now) = stats::cpu_times()
            && let Some(then) = self.last_cpu.replace(Some(now))
        {
            let (busy, total) = (now.0.saturating_sub(then.0), now.1.saturating_sub(then.1));
            load.cpu = if total > 0 { busy as f64 * 100.0 / total as f64 } else { 0.0 };
        }
        if let Some(mem) = stats::memory() {
            load.mem = mem;
        }
        let gpu = self.gpu.reading();
        load.gpu = gpu.load;
        load.gpu_temp = gpu.temperature;
        load.vram_mib = gpu.vram_mib;
        if !baseline {
            let now = Instant::now();
            let mut history = self.history.borrow_mut();
            while history.front().is_some_and(|(t, _)| now.duration_since(*t) > WINDOW) {
                history.pop_front();
            }
            history.push_back((now, load));
        }
        if self.load.replace(load) != load {
            self.changed.emit(&load);
        }
    }

    pub fn load(&self) -> Load {
        self.load.get()
    }

    pub fn connect(&self, f: impl Fn(&Load) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 }
}

pub fn init(shell: &Shell) {
    let stats = Stats::new();
    shell.provide(stats.clone());
    shell.register_panel("system", panel::build);
    shell.register_command("system", "CPU, GPU, memory and swap now", |shell, _| {
        let stats = shell.get::<Stats>().ok_or("system service is missing")?;
        let l = stats.load();
        Ok(format!(
            "cpu {:.0}%  {}ram {} / {}  swap {} / {}",
            l.cpu,
            l.gpu.map(|gpu| format!("gpu {gpu:.0}%  ")).unwrap_or_default(),
            stats::size(l.mem.used),
            stats::size(l.mem.total),
            stats::size(l.mem.swap_used),
            stats::size(l.mem.swap_total)
        ))
    });
}

/// "CPU 12%  GPU 40%  RAM 5.1G  SWP 0.3G" (the GPU where its load is known); a
/// press opens the system panel.
pub fn resources(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(stats) = shell.get::<Stats>() else {
        return util::placeholder("resources");
    };
    let root = gtk::Box::builder().css_classes(["module", "resources"]).build();
    let mut values = Vec::new();
    for tag in ["CPU", "GPU", "RAM", "SWP"] {
        let pair = gtk::Box::builder().css_classes(["res-pair"]).build();
        pair.append(&gtk::Label::builder().label(tag).css_classes(["res-tag", "dim"]).build());
        let value = gtk::Label::builder().css_classes(["res-value", "pixel"]).xalign(0.0).build();
        pair.append(&value);
        root.append(&pair);
        values.push((pair, value));
    }
    shell.anchor_panel("system", &root);
    util::set_pointer(&root);
    let s = shell.clone();
    util::on_press(&root, move || {
        if let Err(e) = s.toggle_panel("system") {
            log::warn!("system: {e}");
        }
    });

    let stats_tip = stats.clone();
    root.set_tooltip_text(Some("System"));
    root.connect_query_tooltip(move |_, _, _, _, tip| {
        let l = stats_tip.load();
        let mem = pct(l.mem.used, l.mem.total);
        tip.set_text(Some(&format!(
            "CPU {:.0}%\n{}Memory {} of {} ({mem:.0}%)\nSwap {} of {}",
            l.cpu,
            l.gpu.map(|gpu| format!("GPU {gpu:.0}%\n")).unwrap_or_default(),
            stats::size(l.mem.used),
            stats::size(l.mem.total),
            stats::size(l.mem.swap_used),
            stats::size(l.mem.swap_total),
        )));
        true
    });

    let weak = root.downgrade();
    let render = move |l: &Load| {
        let Some(_root) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let mem = pct(l.mem.used, l.mem.total);
        let figures = [
            (format!("{:.0}%", l.cpu), l.cpu >= CPU_HOT, true),
            // A busy GPU is a game, not a warning.
            (format!("{:.0}%", l.gpu.unwrap_or_default()), false, l.gpu.is_some()),
            (stats::size(l.mem.used), mem >= MEM_HOT, true),
            (stats::size(l.mem.swap_used), false, l.mem.swap_total > 0),
        ];
        for ((pair, value), (text, hot, shown)) in values.iter().zip(figures) {
            if value.label() != text {
                value.set_label(&text);
            }
            if pair.is_visible() != shown {
                pair.set_visible(shown);
            }
            crate::features::power::set_class(pair, "urgent", hot);
        }
        glib::ControlFlow::Continue
    };
    render(&stats.load());
    stats.connect(render);
    root.upcast()
}
