//! Quick settings, the quickshell right sidebar in one card: battery and power
//! profile, brightness and volume, toggles (Wi-Fi, Bluetooth, microphone,
//! night light, WARP, game mode) and actions. Night light also
//! follows its schedule from here.

mod controls;
mod night;
mod recorder;

pub(crate) use night::{running as night_running, set as set_night_light};

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gio, glib, pango, prelude::*};

use super::audio::pulse::{Audio, AudioState};
use super::audio::slider::Slider;
use super::power::{self, BatState, Power, Screens};
use crate::app::Shell;
use crate::hypr;
use crate::niri::Backend;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

const GAME_ON: &str = "keyword animations:enabled 0; keyword decoration:shadow:enabled 0; \
    keyword decoration:blur:enabled 0; keyword general:gaps_in 0; keyword general:gaps_out 0; \
    keyword general:border_size 1; keyword decoration:rounding 0; keyword general:allow_tearing 1";
/// The same for a Lua config, which has no `keyword`.
const GAME_ON_LUA: &str = "eval hl.config({animations = {enabled = false}, \
    decoration = {shadow = {enabled = false}, blur = {enabled = false}, rounding = 0}, \
    general = {gaps_in = 0, gaps_out = 0, border_size = 1, allow_tearing = true}})";

pub fn init(shell: &Shell) {
    night::init(shell);
    if shell.niri().backend() == Backend::Hyprland {
        crate::anim::set_game_mode(game_mode());
        watch_game_hook(shell);
        let s = shell.clone();
        shell.niri().subscribe(move |change| {
            if change.config { sync_game_mode(&s); }
            glib::ControlFlow::Continue
        });
    }
    let rec = Recording::new();
    shell.provide(rec.clone());
    recorder::init(shell, &rec);
    shell.register_panel("instruments", |s| controls::build(s, "instruments"));
    shell.register_panel("energy", controls::energy);
    shell.register_command("recording", "[start|stop|status]  screen recording bar indicator", move |_, args| {
        match args.first().map(String::as_str) {
            None | Some("status") => Ok(if rec.active() { format!("recording {}", rec.elapsed_text()) } else { "idle".into() }),
            Some("start") => {
                rec.set_active(true);
                Ok("recording".into())
            }
            Some("stop") => {
                rec.set_active(false);
                Ok("idle".into())
            }
            Some(other) => Err(format!("expected start, stop or status, got `{other}`")),
        }
    });
    shell.register_command("game", "[on|off|toggle]  game mode: no animations, blur, gaps or live wallpaper (Hyprland)", |shell, args| {
        let on = match args.first().map(String::as_str) {
            None => return Ok(if game_mode() { "on" } else { "off" }.into()),
            Some("on") => true,
            Some("off") => false,
            Some("toggle") => !game_mode(),
            Some(other) => return Err(format!("expected on, off or toggle, got `{other}`")),
        };
        set_game_mode(shell, on)?;
        Ok(if on { "on" } else { "off" }.into())
    });
}

pub(crate) fn game_mode() -> bool {
    hypr::request("j/getoption animations:enabled")
        .ok()
        .and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["int"].as_i64().map(|i| i == 0).or_else(|| v["bool"].as_bool().map(|b| !b)))
        .unwrap_or(false)
}

pub(crate) fn set_game_mode(shell: &Shell, on: bool) -> Result<(), String> {
    if shell.niri().backend() != Backend::Hyprland {
        return Err("game mode needs Hyprland".into());
    }
    let cmd = match (on, hypr::lua_config()) {
        (true, true) => GAME_ON_LUA.to_owned(),
        (true, false) => format!("[[BATCH]]{GAME_ON}"),
        (false, _) => "reload".to_owned(),
    };
    hypr::request(&cmd).map_err(|e| e.to_string())?;
    apply_game_mode(shell, on);
    Ok(())
}

fn apply_game_mode(shell: &Shell, on: bool) {
    if !crate::anim::set_game_mode(on) { return; }
    super::scene::refresh(shell);
    super::media::frequency::refresh(shell);
}

fn sync_game_mode(shell: &Shell) {
    let s = shell.clone();
    glib::spawn_future_local(async move {
        let on = gio::spawn_blocking(game_mode).await.unwrap_or(false);
        apply_game_mode(&s, on);
    });
}

// The system GameMode hook saves/removes the old Hyprland settings just
// before applying the new ones, without going through the shell toggle.
// Coalesce file events, then let both renderers read the compositor state.
fn watch_game_hook(shell: &Shell) {
    let file = gio::File::for_path(glib::user_runtime_dir().join("gamemode-hypr-state"));
    let Ok(monitor) = file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let pending = Rc::new(Cell::new(None::<glib::SourceId>));
    let s = shell.clone();
    monitor.connect_changed(move |_, _, _, _| {
        if let Some(timer) = pending.take() {
            timer.remove();
        }
        let (s, slot) = (s.clone(), pending.clone());
        pending.set(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            slot.take();
            sync_game_mode(&s);
        })));
    });
    shell.app().connect_shutdown(move |_| { monitor.cancel(); });
}

struct Toggle {
    button: gtk::Button,
    caption: gtk::Label,
    name: String,
}

impl Toggle {
    fn new(glyph: &str, name: &str) -> Self {
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["qt-content"]).build();
        let icon = util::icon(glyph);
        icon.set_halign(gtk::Align::Center);
        icon.add_css_class("qt-glyph");
        content.append(&icon);
        content.append(&gtk::Label::builder().label(name).css_classes(["qt-name"]).build());
        let caption = gtk::Label::builder()
            .css_classes(["qt-caption", "dim"])
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(11)
            .build();
        content.append(&caption);
        let button = gtk::Button::builder().css_classes(["toggle", "qt"]).child(&content).hexpand(true).build();
        util::set_pointer(&button);
        Self { button, caption, name: name.into() }
    }

    fn set(&self, on: bool, caption: &str) {
        if self.button.has_css_class("on") == on && self.caption.label().as_str() == caption {
            return;
        }
        power::set_class(&self.button, "on", on);
        self.caption.set_label(caption);
        let tip = format!("{} · {caption}", self.name);
        self.button.set_tooltip_text(Some(&tip));
        self.button.update_property(&[gtk::accessible::Property::Label(&tip)]);
    }
}

fn on_off(on: bool) -> &'static str {
    if on { t!("On") } else { t!("Off") }
}

fn wifi(t: Rc<Toggle>, shell: &Shell) {
    let Some(network) = shell.get::<crate::features::network::Network>() else {
        t.set(false, t!("No connection"));
        t.button.set_sensitive(false);
        return;
    };
    let weak = Rc::downgrade(&t);
    let apply = move |s: &crate::features::network::NetState| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !s.available {
            t.button.set_sensitive(false);
            t.set(false, t!("No connection"));
        } else {
            let on = s.wireless_enabled.unwrap_or(false);
            let hw = s.wireless_hw_enabled.unwrap_or(true);
            t.button.set_sensitive(hw);
            t.button.set_visible(hw || on);
            t.set(on && hw, if hw { on_off(on) } else { t!("Blocked") });
        }
        glib::ControlFlow::Continue
    };
    let on_map = apply.clone();
    let net_map = network.clone();
    apply(&network.state());
    t.button.connect_map(move |_| {
        on_map(&net_map.state());
    });
    let btn_weak = t.button.downgrade();
    network.subscribe(move |s| {
        let Some(btn) = btn_weak.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        apply(s)
    });
    t.button.connect_clicked(move |_| {
        let state = network.state();
        if state.available {
            network.set_wifi_enabled(!state.wireless_enabled.unwrap_or(false));
        }
    });
}

fn bluetooth(t: Rc<Toggle>, shell: &Shell) {
    let Some(bt) = shell.get::<crate::features::bluetooth::Bluetooth>() else {
        t.button.set_sensitive(false);
        return t.set(false, t!("No adapter"));
    };
    let weak = Rc::downgrade(&t);
    let render = move |state: &crate::features::bluetooth::State| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        t.button.set_sensitive(state.available);
        t.button.set_visible(state.available);
        if !state.available {
            t.set(false, t!("No adapter"));
        } else {
            t.set(state.powered, on_off(state.powered));
        }
        glib::ControlFlow::Continue
    };
    let on_map = render.clone();
    let bt_map = bt.clone();
    render(&bt.state());
    t.button.connect_map(move |_| {
        on_map(&bt_map.state());
    });
    let btn_weak = t.button.downgrade();
    bt.subscribe(move |state| {
        let Some(btn) = btn_weak.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        render(state)
    });
    t.button.connect_clicked(move |_| {
        let state = bt.state();
        if state.available {
            bt.set_powered(!state.powered, |_| {});
        }
    });
}

fn mic(t: Rc<Toggle>, shell: &Shell) {
    let Some(audio) = shell.get::<Audio>() else {
        t.button.set_sensitive(false);
        return t.set(false, t!("No input"));
    };
    let a = audio.clone();
    t.button.connect_clicked(move |_| {
        if let Some(src) = a.state().source {
            a.set_source_mute(!src.mute);
        }
    });
    let weak = Rc::downgrade(&t);
    let render = move |state: &AudioState| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        t.button.set_sensitive(state.source.is_some());
        t.button.set_visible(state.source.is_some());
        match &state.source {
            Some(src) => t.set(!src.mute, on_off(!src.mute)),
            None => t.set(false, t!("No input")),
        }
        glib::ControlFlow::Continue
    };
    let on_map = render.clone();
    let audio_map = audio.clone();
    render(&audio.state());
    t.button.connect_map(move |_| {
        on_map(&audio_map.state());
    });
    let btn_weak = t.button.downgrade();
    audio.connect_changed(move |state| {
        let Some(btn) = btn_weak.upgrade() else { return glib::ControlFlow::Break };
        if !btn.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        render(state)
    });
}

fn awake(t: Rc<Toggle>) {
    t.set(false, t!("Off"));
    let weak = Rc::downgrade(&t);
    let toggle = crate::features::sidebar_right::toggles::idle_action(move |on, hint| {
        if let Some(t) = weak.upgrade() { t.set(on, hint); }
    });
    t.button.connect_clicked(move |_| toggle());
}

fn warp(t: Rc<Toggle>) -> Rc<dyn Fn()> {
    let weak = Rc::downgrade(&t);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let weak = weak.clone();
        run(&["warp-cli", "--accept-tos", "status"], move |ok, out| {
            let Some(t) = weak.upgrade() else { return };
            if !ok || out.contains("daemon") {
                t.set(false, t!("No connection"));
            } else {
                let on = out.contains("Connected");
                t.set(on, if on { tc!("vpn", "Connected") } else { tc!("vpn", "Disconnected") });
            }
        });
    });
    let r = refresh.clone();
    t.clone().button.connect_clicked(move |_| {
        let verb = if t.button.has_css_class("on") { "disconnect" } else { "connect" };
        let r = r.clone();
        run(&["warp-cli", "--accept-tos", verb], move |_, _| r());
    });
    refresh
}

fn game(t: Rc<Toggle>, shell: &Shell) -> Rc<dyn Fn()> {
    let weak = Rc::downgrade(&t);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let weak = weak.clone();
        glib::spawn_future_local(async move {
            let on = gio::spawn_blocking(game_mode).await.unwrap_or(false);
            if let Some(t) = weak.upgrade() {
                t.set(on, on_off(on));
            }
        });
    });
    let s = shell.clone();
    t.clone().button.connect_clicked(move |_| {
        let on = !t.button.has_css_class("on");
        match set_game_mode(&s, on) {
            Ok(()) => t.set(on, on_off(on)),
            Err(e) => log::warn!("game mode: {e}"),
        }
    });
    refresh
}

/// Tracks active `yamato-record` sessions (0 timers while idle, 1 Hz elapsed clock
/// while recording). Click the bar pill to stop the recording.
pub struct Recording {
    started: Cell<Option<std::time::Instant>>,
    timer: RefCell<Option<glib::SourceId>>,
    changed: crate::util::Subscribers<()>,
}

impl Recording {
    fn new() -> Rc<Self> {
        let rec = Rc::new(Self {
            started: Cell::new(None),
            timer: RefCell::default(),
            changed: Default::default(),
        });
        if Self::pid_alive() {
            rec.set_active(true);
        }
        rec
    }

    fn pid_alive() -> bool {
        let path = glib::user_runtime_dir().join("yamato-record.pid");
        let Ok(text) = std::fs::read_to_string(&path) else { return false };
        let Some(pid) = text.lines().next().and_then(|l| l.trim().parse::<u32>().ok()) else { return false };
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }

    pub fn active(&self) -> bool {
        self.started.get().is_some()
    }

    pub fn elapsed_text(&self) -> String {
        let secs = self.started.get().map_or(0, |t| t.elapsed().as_secs());
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    pub fn set_active(self: &Rc<Self>, on: bool) {
        if on {
            if self.started.get().is_none() {
                self.started.set(Some(std::time::Instant::now()));
            }
            if self.timer.borrow().is_none() {
                let weak = Rc::downgrade(self);
                let id = glib::timeout_add_seconds_local(1, move || {
                    let Some(rec) = weak.upgrade() else { return glib::ControlFlow::Break };
                    if !rec.active() || (!util::is_test() && !Self::pid_alive()) {
                        rec.started.set(None);
                        rec.timer.take();
                        rec.changed.emit(&());
                        return glib::ControlFlow::Break;
                    }
                    rec.changed.emit(&());
                    glib::ControlFlow::Continue
                });
                self.timer.replace(Some(id));
            }
        } else {
            self.started.set(None);
            if let Some(id) = self.timer.take() {
                id.remove();
            }
        }
        self.changed.emit(&());
    }
}

/// Bar pill shown only while recording (`● 00:14`); clicking stops the recording.
pub fn recording(shell: &Shell, _monitor: &gtk::gdk::Monitor) -> gtk::Widget {
    let Some(rec) = shell.get::<Recording>() else {
        return util::placeholder("recording");
    };
    let dot = gtk::Label::builder().label("●").css_classes(["urgent"]).build();
    let time = gtk::Label::builder().css_classes(["pixel", "urgent"]).build();
    let row = gtk::Box::builder().spacing(5).build();
    row.append(&dot);
    row.append(&time);
    let button = gtk::Button::builder()
        .css_classes(["module", "recording"])
        .child(&row)
        .tooltip_text(t!("Stop and save the recording"))
        .visible(false)
        .build();
    util::set_pointer(&button);
    let r = rec.clone();
    button.connect_clicked(move |_| {
        if util::is_test() {
            r.set_active(false);
        } else {
            util::spawn_argv(&["yamato-record", "stop"]);
        }
    });
    let update = {
        let (btn, time, rec) = (button.downgrade(), time.downgrade(), Rc::downgrade(&rec));
        move || {
            let (Some(btn), Some(time), Some(rec)) = (btn.upgrade(), time.upgrade(), rec.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let on = rec.active();
            if on {
                time.set_label(&rec.elapsed_text());
            }
            if btn.is_visible() != on {
                btn.set_visible(on);
            }
            glib::ControlFlow::Continue
        }
    };
    update();
    rec.changed.add(move |_| update());
    button.upcast()
}

/// Runs `argv` without blocking; `done` gets success and stdout + stderr.
pub(crate) fn run(argv: &[&str], done: impl FnOnce(bool, String) + 'static) {
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE);
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let proc = match launcher.spawn(&argv) {
        Ok(p) => p,
        Err(e) => return done(false, e.to_string()),
    };
    let p = proc.clone();
    proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |result| match result {
        Ok((out, _)) => done(p.is_successful(), out.map(|s| s.to_string()).unwrap_or_default()),
        Err(e) => done(false, e.to_string()),
    });
}

