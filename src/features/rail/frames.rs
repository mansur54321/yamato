//! A bounded presentation check for the bar. GTK's frame clock drives a
//! highlight across the actual selected stop without changing workspace.
//! Report paint and presentation intervals separately. No sampler at idle.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::LayerShell;

use super::stations::Stations;
use crate::app::Shell;

#[derive(Default)]
struct Probe {
    stops: RefCell<Vec<(String, glib::WeakRef<gtk::Widget>)>>,
    report: RefCell<String>,
    running: Cell<bool>,
}

pub(super) fn init(shell: &Shell) {
    let probe = Rc::new(Probe::default());
    shell.provide(probe.clone());
    shell.register_command(
        "frames",
        "[test|spectrum]  measure the workspace marker or reactive wallpaper for two seconds",
        move |s, args| match args {
            [] => Ok(probe.report.borrow().clone()),
            [arg] if arg == "test" || arg == "spectrum" => probe.start(s, arg == "spectrum"),
            _ => Err("usage: frames [test|spectrum]".into()),
        },
    );
}

pub(in crate::features) fn attach(shell: &Shell, monitor: &gdk::Monitor, stops: &impl IsA<gtk::Widget>) {
    if let Some(probe) = shell.get::<Probe>() {
        let mut list = probe.stops.borrow_mut();
        list.retain(|(_, w)| w.upgrade().is_some());
        list.push((monitor.connector().unwrap_or_default().to_string(), stops.as_ref().downgrade()));
    }
}

impl Probe {
    fn start(self: &Rc<Self>, shell: &Shell, spectrum: bool) -> Result<String, String> {
        if self.running.get() {
            return Err("measurement already in progress".into());
        }
        let monitor = shell.focused_monitor().ok_or("no monitor")?;
        let output = monitor.connector().unwrap_or_default();
        let rail = if spectrum {
            shell.app().windows().into_iter()
                .find(|w| w.has_css_class("yamato-frequency") && w.is_mapped() && w.monitor().as_ref() == Some(&monitor))
                .ok_or("choose an album wallpaper and play audio before measuring")?
                .upcast::<gtk::Widget>()
        } else {
            self.stops.borrow().iter()
                .find_map(|(id, w)| w.upgrade().filter(|s| id == output.as_str() && s.is_mapped()))
                .ok_or("show the workspace marker before measuring")?
        };
        let hz = monitor.refresh_rate() as f64 / 1000.0;
        let frames = Rc::new(RefCell::new(Vec::with_capacity(512)));
        let samples = frames.clone();
        let start = Instant::now();
        self.running.set(true);
        self.report.replace("sampling".into());
        rail.add_tick_callback(move |w, clock| {
            let elapsed = start.elapsed().as_secs_f32();
            let sheen = if elapsed >= 2.1 { 0. } else { (elapsed * 2.0).fract() };
            if let Some(stops) = w.downcast_ref::<Stations>() {
                stops.set_sheen(sheen);
            } else if let Some(strip) = w.downcast_ref::<crate::features::workspaces::Strip>() {
                strip.set_sheen(sheen);
            }
            if elapsed >= 2.1 { return glib::ControlFlow::Break; }
            if elapsed >= 0.1
                && let Some(frame) = clock.current_timings()
            {
                samples.borrow_mut().push(frame);
            }
            glib::ControlFlow::Continue
        });
        let probe = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(2300), move || {
            let frames = frames.borrow();
            let submitted: Vec<_> = frames.iter().map(gdk::FrameTimings::frame_time).collect();
            let presented: Vec<_> = frames
                .iter()
                .filter(|f| f.result() == gdk::FrameResult::Presented)
                .map(gdk::FrameTimings::presentation_time)
                .filter(|t| *t > 0)
                .collect();
            let discarded = frames.iter().filter(|f| f.result() == gdk::FrameResult::Discarded).count();
            let result = format!(
                "{output} {hz:.2} Hz · ticks {} · presented {} · discarded {discarded}",
                timing(&submitted),
                timing(&presented)
            );
            log::info!("{}: {result}", if spectrum { "frequency" } else { "rail" });
            probe.report.replace(result);
            probe.running.set(false);
        });
        Ok("sampling".into())
    }
}

fn timing(times: &[i64]) -> String {
    let mut intervals: Vec<_> = times.windows(2).map(|t| t[1] - t[0]).filter(|d| *d > 0).collect();
    if intervals.is_empty() {
        return "n/a".into();
    }
    intervals.sort_unstable();
    let n = intervals.len();
    // Count the whole two-second sample, including dropped or missing
    // feedback at either edge. Intervals measure spacing, not throughput.
    let rate = times.len() as f64 / 2.;
    let ms = |p: usize| intervals[(n - 1) * p / 100] as f64 / 1000.0;
    format!("{} frames, {rate:.1} fps, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms", times.len(), ms(50), ms(95), ms(100))
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_refresh_rate_substitution() {
        assert_eq!(super::timing(&[]), "n/a");
        let times = (0..400).map(|n| n * 5000).collect::<Vec<_>>();
        assert!(super::timing(&times).contains("200.0 fps"));
        assert!(super::timing(&times[84..]).contains("158.0 fps"));
    }
}
