//! The monitor and the overlay share the last minute of samples.
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use gtk::{gdk, glib, gsk, prelude::*, subclass::prelude::*};

use super::{Load, Stats, WINDOW, pct};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Cpu,
    Ram,
    Swap,
    Gpu,
    Vram,
}

impl Metric {
    pub fn percent(self, load: Load) -> Option<f64> {
        let m = load.mem;
        match self {
            Self::Cpu => Some(load.cpu),
            Self::Gpu => load.gpu,
            Self::Ram => (m.total > 0).then(|| pct(m.used, m.total)),
            Self::Swap => (m.swap_total > 0).then(|| pct(m.swap_used, m.swap_total)),
            Self::Vram => load.vram_mib.filter(|&(_, total)| total > 0).map(|(used, total)| pct(used, total)),
        }
    }
}

/// Native GSK sparkline widget: avoids allocating & uploading a CPU Cairo
/// `ImageSurface` to the GPU on every 2-second bar tick.
mod spark_imp {
    use super::*;

    #[derive(Default)]
    pub struct Sparkline {
        pub stats: OnceCell<Rc<Stats>>,
        pub metric: Cell<Option<Metric>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sparkline {
        const NAME: &'static str = "YamatoSparkline";
        type Type = super::Sparkline;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Sparkline {}

    impl WidgetImpl for Sparkline {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (Some(stats), Some(metric)) = (self.stats.get(), self.metric.get()) else { return };
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let history = stats.history.borrow();
            let Some(&(now, _)) = history.back() else { return };
            let seconds = now.duration_since(history[0].0).as_secs_f32().max(6.0);
            let builder = gsk::PathBuilder::new();
            let mut open = false;
            for &(at, sample) in history.iter() {
                let Some(value) = metric.percent(sample) else {
                    open = false;
                    continue;
                };
                let x = 1.0 + (w - 2.0) * (1.0 - now.duration_since(at).as_secs_f32() / seconds);
                let y = 1.0 + (h - 2.0) * (1.0 - value.clamp(0.0, 100.0) as f32 / 100.0);
                if open {
                    builder.line_to(x, y);
                } else {
                    builder.move_to(x, y);
                    open = true;
                }
            }
            let path = builder.to_path();
            let mut color = widget.color();
            color.set_alpha(0.89);
            let stroke = gsk::Stroke::new(1.45);
            stroke.set_line_join(gsk::LineJoin::Round);
            stroke.set_line_cap(gsk::LineCap::Round);
            snapshot.append_stroke(&path, &stroke, &color);
        }
    }
}

glib::wrapper! {
    pub struct Sparkline(ObjectSubclass<spark_imp::Sparkline>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Sparkline {
    pub fn new(stats: Rc<Stats>, metric: Metric, width: i32, height: i32) -> Self {
        let s: Self = glib::Object::new();
        let _ = s.imp().stats.set(stats);
        s.imp().metric.set(Some(metric));
        s.set_size_request(width, height);
        s
    }
}

/// Same scale as the full graph, with no axes at bar size.
#[allow(dead_code)]
pub fn sparkline(stats: &Stats, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, h: i32, metric: Metric) {
    let history = stats.history.borrow();
    let Some(&(now, _)) = history.back() else { return };
    let c = area.color();
    cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), 0.89);
    cr.set_line_width(1.45);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    let seconds = now.duration_since(history[0].0).as_secs_f64().max(6.);
    for &(at, sample) in history.iter() {
        let Some(value) = metric.percent(sample) else {
            cr.new_sub_path();
            continue;
        };
        let x = 1. + f64::from(w - 2) * (1. - now.duration_since(at).as_secs_f64() / seconds);
        cr.line_to(x, 1. + f64::from(h - 2) * (1. - value.clamp(0., 100.) / 100.));
    }
    let _ = cr.stroke();
}

/// Leave unsampled time blank. Missing readings break the line.
pub fn draw(
    stats: &Stats,
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    width: i32,
    height: i32,
    series: &[(Metric, gdk::RGBA)],
) {
    let history = stats.history.borrow();
    let Some(&(now, _)) = history.back() else { return };
    let (w, h) = (f64::from(width) - 6.0, f64::from(height) - 8.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    cr.translate(3.0, 4.0);
    let grid = area.color();
    cr.set_source_rgba(grid.red().into(), grid.green().into(), grid.blue().into(), 0.14);
    cr.set_line_width(1.0);
    for y in [0.5, (h / 2.0).floor() + 0.5, h - 0.5] {
        cr.move_to(0.0, y);
        cr.line_to(w, y);
    }
    let _ = cr.stroke();
    cr.set_line_width(1.75);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    for (metric, color) in series {
        let (r, g, b) = (color.red().into(), color.green().into(), color.blue().into());
        let points: Vec<_> = history
            .iter()
            .map(|&(t, load)| {
                let v = metric.percent(load)?;
                let x = w * (1. - now.duration_since(t).as_secs_f64() / WINDOW.as_secs_f64());
                Some((x, h * (1. - v.clamp(0., 100.) / 100.)))
            })
            .collect();
        let gradient = gtk::cairo::LinearGradient::new(0., 0., 0., h);
        gradient.add_color_stop_rgba(0., r, g, b, 0.38);
        gradient.add_color_stop_rgba(1., r, g, b, 0.02);
        for run in points.split(Option::is_none) {
            let (Some(Some((x0, y0))), Some(Some((end, _)))) = (run.first(), run.last()) else { continue };
            cr.move_to(*x0, *y0);
            for &(x, y) in run.iter().skip(1).flatten() {
                cr.line_to(x, y);
            }
            cr.set_source_rgb(r, g, b);
            let _ = cr.stroke_preserve();
            cr.line_to(*end, h);
            cr.line_to(*x0, h);
            cr.close_path();
            let _ = cr.set_source(&gradient);
            let _ = cr.fill();
        }
        if let Some(Some((x, y))) = points.last() {
            cr.set_source_rgb(r, g, b);
            cr.arc(*x, *y, 3., 0., std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_gpu_and_unconfigured_swap_have_gaps() {
        let l = Load::default();
        for metric in [Metric::Gpu, Metric::Vram, Metric::Swap, Metric::Ram] {
            assert_eq!(metric.percent(l), None);
        }
    }

    #[test]
    fn video_memory_is_separate_from_load_and_ram() {
        let mut load = Load { gpu: Some(0.), vram_mib: Some((1024, 4096)), ..Default::default() };
        load.mem.used = 300;
        load.mem.total = 400;
        assert_eq!(Metric::Ram.percent(load), Some(75.));
        assert_eq!(Metric::Gpu.percent(load), Some(0.));
        assert_eq!(Metric::Vram.percent(load), Some(25.));
    }
}
