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

struct Config {
    focus: u64,
    brk: u64,
    long: u64,
    cycles: u32,
}

impl Config {
    fn load() -> Config {
        let v = std::fs::read_to_string(glib::user_config_dir().join("illogical-impulse/config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .map(|v| v["time"]["pomodoro"].clone())
            .unwrap_or_default();
        let get = |key: &str, default: u64| v[key].as_u64().filter(|&n| n > 0).unwrap_or(default);
        Config {
            focus: get("focus", 1500),
            brk: get("breakTime", 300),
            long: get("longBreak", 900),
            cycles: get("cyclesBeforeLongBreak", 4) as u32,
        }
    }
}

pub struct Timers {
    shell: Shell,
    config: Config,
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
}

impl Timers {
    pub fn new(shell: &Shell) -> Rc<Self> {
        let config = Config::load();
        Rc::new(Timers {
            shell: shell.clone(),
            pomo_left: Cell::new(config.focus),
            config,
            pomo_running: Cell::new(false),
            is_break: Cell::new(false),
            cycle: Cell::new(0),
            pomo_start: Cell::new(Instant::now()),
            pomo_tick: RefCell::default(),
            sw_running: Cell::new(false),
            sw_start: Cell::new(Instant::now()),
            sw_elapsed: Cell::new(Duration::ZERO),
            laps: RefCell::default(),
        })
    }

    fn long_break(&self) -> bool {
        self.is_break.get() && self.cycle.get() + 1 == self.config.cycles
    }

    fn lap_duration(&self) -> u64 {
        if self.long_break() {
            self.config.long
        } else if self.is_break.get() {
            self.config.brk
        } else {
            self.config.focus
        }
    }

    /// ii's refreshPomodoro: switches phase when the time is up.
    fn refresh_pomodoro(&self) {
        let elapsed = self.pomo_start.get().elapsed().as_secs();
        if elapsed >= self.lap_duration() {
            self.is_break.set(!self.is_break.get());
            self.pomo_start.set(Instant::now());
            let minutes = |s: u64| s / 60;
            let message = if self.long_break() {
                format!("🌿 Long break: {} minutes", minutes(self.config.long))
            } else if self.is_break.get() {
                format!("☕ Break: {} minutes", minutes(self.config.brk))
            } else {
                format!("🔴 Focus: {} minutes", minutes(self.config.focus))
            };
            self.shell.notify("Pomodoro", &message);
            if !self.is_break.get() {
                self.cycle.set((self.cycle.get() + 1) % self.config.cycles.max(1));
            }
        }
        let elapsed = self.pomo_start.get().elapsed().as_secs();
        self.pomo_left.set(self.lap_duration().saturating_sub(elapsed));
    }

    fn toggle_pomodoro(self: &Rc<Self>) {
        let running = !self.pomo_running.get();
        self.pomo_running.set(running);
        if let Some(id) = self.pomo_tick.take() {
            id.remove();
        }
        if !running {
            return;
        }
        let done = self.lap_duration() - self.pomo_left.get();
        self.pomo_start.set(Instant::now() - Duration::from_secs(done));
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(Duration::from_millis(200), move || match weak.upgrade() {
            Some(t) => {
                t.refresh_pomodoro();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        self.pomo_tick.replace(Some(id));
    }

    fn reset_pomodoro(&self) {
        self.pomo_running.set(false);
        if let Some(id) = self.pomo_tick.take() {
            id.remove();
        }
        self.is_break.set(false);
        self.cycle.set(0);
        self.pomo_start.set(Instant::now());
        self.pomo_left.set(self.config.focus);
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
    }

    fn lap_or_reset(&self) {
        if self.sw_running.get() {
            self.laps.borrow_mut().push(self.stopwatch());
        } else {
            self.sw_elapsed.set(Duration::ZERO);
            self.laps.borrow_mut().clear();
        }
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
    let tabs = super::subtabs(&stack, &[("pomodoro", "search_activity", "Pomodoro"), ("stopwatch", "timer", "Stopwatch")]);
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sbr-timer"]).spacing(5).build();
    root.append(&tabs);
    root.append(&stack);

    // Labels follow the timers only while the page is on screen.
    let tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    let t = tick.clone();
    root.connect_map(move |_| {
        update_pomo();
        update_sw();
        let (p, s) = (update_pomo.clone(), update_sw.clone());
        let id = glib::timeout_add_local(Duration::from_millis(30), move || {
            p();
            s();
            glib::ControlFlow::Continue
        });
        if let Some(old) = t.replace(Some(id)) {
            old.remove();
        }
    });
    root.connect_unmap(move |_| {
        if let Some(id) = tick.take() {
            id.remove();
        }
    });
    root
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).css_classes(["sbr-timer-button"]).width_request(90).height_request(35).build()
}

fn buttons(a: &gtk::Button, b: &gtk::Button) -> gtk::Box {
    let row = gtk::Box::builder().halign(gtk::Align::Center).spacing(10).css_classes(["sbr-timer-buttons"]).build();
    row.append(a);
    row.append(b);
    row
}

fn pomodoro(timers: &Rc<Timers>) -> (gtk::Box, Rc<dyn Fn()>) {
    let progress = Rc::new(Cell::new(1.0f64));
    let ring = gtk::DrawingArea::builder().content_width(200).content_height(200).css_classes(["sbr-ring"]).build();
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

    let start = button("Start");
    let reset = button("Reset");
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
        phase.set_label(if t.long_break() { "Long break" } else if t.is_break.get() { "Break" } else { "Focus" });
        cycle.set_label(&(t.cycle.get() + 1).to_string());
        start.set_label(if running { "Pause" } else if left == t.config.focus { "Start" } else { "Resume" });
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

    let start = button("Start");
    let lap = button("Reset");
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
        start.set_label(if running { "Pause" } else if elapsed.is_zero() { "Start" } else { "Resume" });
        set_class(&start, "running", running);
        lap.set_label(if running { "Lap" } else { "Reset" });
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
