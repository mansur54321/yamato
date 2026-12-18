//! ii's TimerService and its two pages: a pomodoro (focus, break, a long break
//! every `cyclesBeforeLongBreak`, a notification at each switch) and a stopwatch
//! with laps. Durations come from ii's `time.pomodoro` config. The timers belong
//! to the shell, not the sidebar, so they keep going while it is closed.

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{glib, prelude::*};

use crate::app::Shell;
use crate::features::power::set_class;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    focus: u64,
    brk: u64,
    long: u64,
    cycles: u32,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct PomoToml {
    focus_min: u64,
    break_min: u64,
    long_break_min: u64,
    cycles: u32,
}

impl Config {
    fn duration(self, on_break: bool, cycle: u32) -> u64 {
        if !on_break { self.focus } else if cycle + 1 >= self.cycles { self.long } else { self.brk }
    }

    fn load() -> Config {
        let v = std::fs::read_to_string(glib::user_config_dir().join("illogical-impulse/config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .map(|v| v["time"]["pomodoro"].clone())
            .unwrap_or_default();
        let get = |key: &str, default: u64| v[key].as_u64().filter(|&n| n > 0).unwrap_or(default);
        let toml: PomoToml = crate::config::section("pomodoro");
        Config {
            focus: if toml.focus_min > 0 { toml.focus_min * 60 } else { get("focus", 1500) },
            brk: if toml.break_min > 0 { toml.break_min * 60 } else { get("breakTime", 300) },
            long: if toml.long_break_min > 0 { toml.long_break_min * 60 } else { get("longBreak", 900) },
            cycles: if toml.cycles > 0 { toml.cycles } else { get("cyclesBeforeLongBreak", 4) as u32 },
        }
    }
}

pub struct Timers {
    shell: Shell,
    config: Cell<Config>,
    /// Pausing and editing settings must not shorten the phase already in progress.
    phase: Cell<Config>,
    pomo_running: Cell<bool>,
    is_break: Cell<bool>,
    cycle: Cell<u32>,
    /// When the current phase started, shifted on pause so the time left holds.
    pomo_start: Cell<Instant>,
    pomo_left: Cell<u64>,
    pomo_tick: RefCell<Option<glib::SourceId>>,
    sw_running: Cell<bool>,
    sw_start: Cell<Instant>,
    sw_elapsed: Cell<Duration>,
    laps: RefCell<Vec<Duration>>,
    changed: crate::util::Subscribers<()>,
}

impl Timers {
    pub fn new(shell: &Shell) -> Rc<Self> {
        let config = Config::load();
        let timers = Rc::new(Timers {
            shell: shell.clone(),
            pomo_left: Cell::new(config.focus),
            config: Cell::new(config),
            phase: Cell::new(config),
            pomo_running: Cell::new(false),
            is_break: Cell::new(false),
            cycle: Cell::new(0),
            pomo_start: Cell::new(Instant::now()),
            pomo_tick: RefCell::default(),
            sw_running: Cell::new(false),
            sw_start: Cell::new(Instant::now()),
            sw_elapsed: Cell::new(Duration::ZERO),
            laps: RefCell::default(),
            changed: Default::default(),
        });
        // `[pomodoro]` changed: new lengths from the next phase; a timer that has
        // not started yet shows the new focus length at once.
        let weak = Rc::downgrade(&timers);
        crate::config::connect_changed(move || {
            let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
            let fresh = Config::load();
            let old = t.config.replace(fresh);
            if old != fresh && !t.pomo_running.get() && !t.is_break.get() && t.pomo_left.get() == t.phase.get().focus {
                t.phase.set(fresh);
                t.pomo_left.set(fresh.focus);
                t.changed.emit(&());
            }
            glib::ControlFlow::Continue
        });
        timers
    }

    fn long_break(&self) -> bool {
        self.is_break.get() && self.cycle.get() + 1 >= self.phase.get().cycles
    }

    fn lap_duration(&self) -> u64 {
        self.phase.get().duration(self.is_break.get(), self.cycle.get())
    }

    /// ii's refreshPomodoro: switches phase when the time is up.
    fn refresh_pomodoro(&self) {
        let elapsed = self.pomo_start.get().elapsed().as_secs();
        if elapsed >= self.lap_duration() {
            let was_long = self.long_break();
            self.phase.set(self.config.get());
            self.is_break.set(!self.is_break.get());
            self.pomo_start.set(Instant::now());
            let minutes = |s: u64| s / 60;
            let message = if self.long_break() {
                t!("Long break for {} min", minutes(self.config.get().long))
            } else if self.is_break.get() {
                t!("Break for {} min", minutes(self.config.get().brk))
            } else {
                t!("Time to work · {} min", minutes(self.config.get().focus))
            };
            self.shell.notify_critical(t!("Focus"), &message);
            if !self.is_break.get() {
                self.cycle.set(if was_long { 0 } else { (self.cycle.get() + 1) % self.config.get().cycles.max(1) });
            }
        }
        let elapsed = self.pomo_start.get().elapsed().as_secs();
        let left = self.lap_duration().saturating_sub(elapsed);
        if self.pomo_left.replace(left) != left {
            self.changed.emit(&());
        }
    }

    pub fn focus_state(&self) -> (u64, bool, bool) {
        (self.pomo_left.get(), self.pomo_running.get(), self.is_break.get())
    }

    pub fn on_tick(&self, handler: impl Fn() -> glib::ControlFlow + 'static) {
        self.changed.add(move |_| handler());
    }

    pub fn toggle_pomodoro(self: &Rc<Self>) {
        let running = !self.pomo_running.get();
        self.pomo_running.set(running);
        if let Some(id) = self.pomo_tick.take() {
            id.remove();
        }
        if !running {
            self.changed.emit(&());
            return;
        }
        let done = self.lap_duration().saturating_sub(self.pomo_left.get());
        self.pomo_start.set(Instant::now() - Duration::from_secs(done));
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(t) => {
                t.refresh_pomodoro();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        self.pomo_tick.replace(Some(id));
        self.changed.emit(&());
    }

    fn reset_pomodoro(&self) {
        self.pomo_running.set(false);
        if let Some(id) = self.pomo_tick.take() {
            id.remove();
        }
        self.is_break.set(false);
        self.cycle.set(0);
        self.phase.set(self.config.get());
        self.pomo_start.set(Instant::now());
        self.pomo_left.set(self.config.get().focus);
        self.changed.emit(&());
    }

    fn stopwatch(&self) -> Duration {
        if self.sw_running.get() { self.sw_start.get().elapsed() } else { self.sw_elapsed.get() }
    }

    fn toggle_stopwatch(&self) {
        if self.sw_running.get() {
            self.sw_elapsed.set(self.sw_start.get().elapsed());
            self.sw_running.set(false);
        } else {
            if self.sw_elapsed.get().is_zero() {
                self.laps.borrow_mut().clear();
            }
            self.sw_start.set(Instant::now() - self.sw_elapsed.get());
            self.sw_running.set(true);
        }
        self.changed.emit(&());
    }

    fn lap_or_reset(&self) {
        if self.sw_running.get() {
            self.laps.borrow_mut().push(self.stopwatch());
        } else {
            self.sw_elapsed.set(Duration::ZERO);
            self.laps.borrow_mut().clear();
        }
        self.changed.emit(&());
    }
}

/// The Pomodoro / Stopwatch pages.
pub fn view(timers: &Rc<Timers>) -> gtk::Box {
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .vexpand(true)
        .build();
    let (pomodoro, update_pomo) = pomodoro(timers);
    let (stopwatch, update_sw) = stopwatch(timers);
    stack.add_named(&pomodoro, Some("pomodoro"));
    stack.add_named(&stopwatch, Some("stopwatch"));
    let tabs = super::subtabs(&stack, &[("pomodoro", "search_activity", t!("Focus")), ("stopwatch", "timer", t!("Stopwatch"))]);
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sbr-timer"]).spacing(5).build();
    root.append(&tabs);
    root.append(&stack);

    // Zero idle CPU: only run the 30ms display timer while the stopwatch is running
    // AND this page is mapped; Pomodoro updates are pushed on state/second changes.
    let sw_tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    let sw_page = stopwatch.downgrade();
    let sync: Rc<dyn Fn()> = {
        let (timers, root_weak, sw_tick, update_pomo, update_sw) =
            (timers.clone(), root.downgrade(), sw_tick.clone(), update_pomo.clone(), update_sw.clone());
        Rc::new(move || {
            let mapped = root_weak.upgrade().is_some_and(|r| r.is_mapped());
            if mapped {
                update_pomo();
                update_sw();
            }
            let want_sw = mapped && timers.sw_running.get() && sw_page.upgrade().is_some_and(|w| w.is_mapped());
            if want_sw && sw_tick.borrow().is_none() {
                let (s, t, tick_slot) = (update_sw.clone(), timers.clone(), sw_tick.clone());
                let id = glib::timeout_add_local(Duration::from_millis(33), move || {
                    s();
                    if t.sw_running.get() {
                        glib::ControlFlow::Continue
                    } else {
                        tick_slot.take();
                        glib::ControlFlow::Break
                    }
                });
                sw_tick.replace(Some(id));
            } else if !want_sw
                && let Some(id) = sw_tick.take()
            {
                id.remove();
            }
        })
    };
    let s = sync.clone();
    root.connect_map(move |_| s());
    let s = sync.clone();
    stopwatch.connect_map(move |_| s());
    let tick_unmap = sw_tick.clone();
    stopwatch.connect_unmap(move |_| {
        if let Some(id) = tick_unmap.take() {
            id.remove();
        }
    });
    let root_weak = root.downgrade();
    let s = sync.clone();
    timers.changed.add(move |_| {
        if root_weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        s();
        glib::ControlFlow::Continue
    });
    root
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).css_classes(["sbr-timer-button"]).width_request(123).height_request(37).build()
}

fn buttons(a: &gtk::Button, b: &gtk::Button) -> gtk::Box {
    let row = gtk::Box::builder().halign(gtk::Align::Center).spacing(10).css_classes(["sbr-timer-buttons"]).build();
    row.append(a);
    row.append(b);
    row
}

fn pomodoro(timers: &Rc<Timers>) -> (gtk::Box, Rc<dyn Fn()>) {
    let progress = Rc::new(Cell::new(1.0f64));
    let ring = gtk::DrawingArea::builder().css_classes(["sbr-ring"]).build();
    let p = progress.clone();
    ring.set_draw_func(move |area, cr, w, h| {
        let color = area.color();
        let (line, r) = (8.0, f64::from(w.min(h)) / 2.0 - 4.0);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        cr.set_line_width(line);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), 0.25);
        cr.arc(cx, cy, r, 0.0, 2.0 * PI);
        let _ = cr.stroke();
        let value = p.get().clamp(0.0, 1.0);
        if value > 0.0 {
            cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
            cr.arc(cx, cy, r, -PI / 2.0, -PI / 2.0 + value * 2.0 * PI);
            let _ = cr.stroke();
        }
    });
    let time = gtk::Label::builder().css_classes(["sbr-timer-big"]).build();
    let phase = gtk::Label::builder().css_classes(["sbr-timer-phase"]).build();
    let center = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    center.append(&time);
    center.append(&phase);
    let cycle = gtk::Label::builder()
        .css_classes(["sbr-timer-cycle"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .width_request(36)
        .height_request(36)
        .build();
    let overlay = gtk::Overlay::builder().child(&ring).halign(gtk::Align::Center).build();
    overlay.add_overlay(&center);
    overlay.add_overlay(&cycle);

    let start = button(t!("Start"));
    let reset = button(t!("Reset"));
    reset.add_css_class("reset");
    let t = timers.clone();
    start.connect_clicked(move |_| t.toggle_pomodoro());
    let t = timers.clone();
    reset.connect_clicked(move |_| t.reset_pomodoro());

    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).spacing(10).build();
    page.append(&overlay);
    page.append(&buttons(&start, &reset));

    let t = timers.clone();
    let update: Rc<dyn Fn()> = Rc::new(move || {
        let (left, lap) = (t.pomo_left.get(), t.lap_duration());
        let running = t.pomo_running.get();
        time.set_label(&format!("{:02}:{:02}", left / 60, left % 60));
        phase.set_label(if t.long_break() { t!("Long break") } else if t.is_break.get() { t!("Break") } else { t!("Work") });
        cycle.set_label(&(t.cycle.get() + 1).to_string());
        start.set_label(if running { t!("Pause") } else if left == lap && !t.is_break.get() { t!("Start") } else { t!("Resume") });
        set_class(&start, "running", running);
        reset.set_sensitive(left < lap || t.cycle.get() > 0 || t.is_break.get());
        let value = left as f64 / lap.max(1) as f64;
        if (progress.replace(value) - value).abs() > f64::EPSILON {
            ring.queue_draw();
        }
    });
    (page, update)
}

fn stopwatch(timers: &Rc<Timers>) -> (gtk::Box, Rc<dyn Fn()>) {
    let main = gtk::Label::builder().css_classes(["sbr-timer-big"]).build();
    let cents = gtk::Label::builder().css_classes(["sbr-timer-big", "dim"]).build();
    let clock = gtk::Box::builder().halign(gtk::Align::Center).build();
    clock.append(&main);
    clock.append(&cents);
    let laps = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["sbr-laps"]).build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&laps)
        .vexpand(true)
        .build();

    let start = button(t!("Start"));
    let lap = button(t!("Reset"));
    let t = timers.clone();
    start.connect_clicked(move |_| t.toggle_stopwatch());
    let t = timers.clone();
    lap.connect_clicked(move |_| t.lap_or_reset());

    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    page.append(&clock);
    page.append(&scroll);
    page.append(&buttons(&start, &lap));

    let t = timers.clone();
    let shown = Cell::new(usize::MAX);
    let update: Rc<dyn Fn()> = Rc::new(move || {
        let elapsed = t.stopwatch();
        let running = t.sw_running.get();
        let cs = elapsed.as_millis() / 10;
        main.set_label(&format!("{:02}:{:02}", cs / 6000, cs / 100 % 60));
        cents.set_label(&format!(".{:02}", cs % 100));
        start.set_label(if running { t!("Pause") } else if elapsed.is_zero() { t!("Start") } else { t!("Resume") });
        set_class(&start, "running", running);
        lap.set_label(if running { t!("Lap") } else { t!("Reset") });
        set_class(&lap, "reset", !running);
        lap.set_sensitive(running || !elapsed.is_zero());
        let list = t.laps.borrow();
        if shown.replace(list.len()) != list.len() {
            while let Some(child) = laps.first_child() {
                laps.remove(&child);
            }
            for (i, at) in list.iter().enumerate().rev() {
                let prev = if i == 0 { Duration::ZERO } else { list[i - 1] };
                let row = gtk::Box::builder().css_classes(["sbr-lap"]).spacing(10).build();
                row.append(&gtk::Label::builder().label(format!("{}.", i + 1)).css_classes(["sbr-lap-n"]).build());
                row.append(&gtk::Label::builder().label(format_cs(*at)).hexpand(true).xalign(0.0).build());
                row.append(&gtk::Label::builder().label(format!("+{}", format_cs(*at - prev))).css_classes(["sbr-lap-diff"]).build());
                laps.append(&row);
            }
        }
    });
    (page, update)
}

fn format_cs(d: Duration) -> String {
    let cs = d.as_millis() / 10;
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_lengths_follow_cycles() {
        let config = Config { focus: 1500, brk: 300, long: 900, cycles: 4 };
        assert_eq!(config.duration(false, 3), 1500);
        assert_eq!(config.duration(true, 2), 300);
        assert_eq!(config.duration(true, 3), 900);
        assert_eq!(Config { cycles: 2, ..config }.duration(true, 3), 900);
    }
}
