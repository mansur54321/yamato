//! Quick settings, the quickshell right sidebar in one card: battery and power
//! profile, brightness and volume, toggles (Wi-Fi, Bluetooth, microphone,
//! do-not-disturb, night light, WARP, game mode) and actions. Night light also
//! follows its schedule from here.

mod night;

pub(crate) use night::{running as night_running, set as set_night_light};

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gio, glib, pango, prelude::*};

use super::audio::pulse::{Audio, AudioState};
use super::audio::slider::Slider;
use super::power::{self, BatState, Power, Screens};
use crate::app::Shell;
use crate::dbus;
use crate::niri::Backend;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;
use crate::hypr;

const NM: &str = "org.freedesktop.NetworkManager";
const GAME_ON: &str = "keyword animations:enabled 0; keyword decoration:shadow:enabled 0; \
    keyword decoration:blur:enabled 0; keyword general:gaps_in 0; keyword general:gaps_out 0; \
    keyword general:border_size 1; keyword decoration:rounding 0; keyword general:allow_tearing 1";
/// The same for a Lua config, which has no `keyword`.
const GAME_ON_LUA: &str = "eval hl.config({animations = {enabled = false}, \
    decoration = {shadow = {enabled = false}, blur = {enabled = false}, rounding = 0}, \
    general = {gaps_in = 0, gaps_out = 0, border_size = 1, allow_tearing = true}})";

pub fn init(shell: &Shell) {
    night::init(shell);
    shell.register_panel("quick", build);
    shell.register_command("game", "[on|off|toggle]  game mode: no animations, blur or gaps (Hyprland)", |shell, args| {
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
    hypr::request(&cmd).map(|_| ()).map_err(|e| e.to_string())
}

/// A square toggle: glyph over a two-line caption.
struct Toggle {
    button: gtk::Button,
    caption: gtk::Label,
}

impl Toggle {
    fn new(glyph: &str, name: &str) -> Self {
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["qt-content"]).build();
        content.append(&gtk::Label::builder().label(glyph).css_classes(["qt-glyph", "display"]).build());
        content.append(&gtk::Label::builder().label(name).css_classes(["qt-name"]).build());
        let caption = gtk::Label::builder()
            .css_classes(["qt-caption", "dim"])
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(11)
            .build();
        content.append(&caption);
        let button = gtk::Button::builder().css_classes(["toggle", "qt"]).child(&content).hexpand(true).build();
        Self { button, caption }
    }

    fn set(&self, on: bool, caption: &str) {
        power::set_class(&self.button, "on", on);
        self.caption.set_label(caption);
    }
}

struct View {
    root: gtk::Box,
    battery: gtk::Label,
    battery_sub: gtk::Label,
    profile_buttons: Vec<(String, gtk::Button)>,
    brightness: Option<Slider>,
    /// Signal handlers hold toggles weakly; the view keeps them.
    _toggles: Vec<Rc<Toggle>>,
    open: Cell<bool>,
}

fn build(shell: &Shell) -> Panel {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["quick-panel"]).build();

    // Battery and power profile.
    let battery = gtk::Label::builder().xalign(0.0).css_classes(["panel-title"]).build();
    let battery_sub = gtk::Label::builder().xalign(0.0).css_classes(["dim"]).build();
    let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["qs-head"]).build();
    head.append(&battery);
    head.append(&battery_sub);
    root.append(&head);
    let power = shell.get::<Power>();
    let profiles = gtk::Box::builder().css_classes(["qs-profiles"]).homogeneous(true).build();
    let mut profile_buttons = Vec::new();
    for (id, glyph, name) in power::PROFILES {
        let button = gtk::Button::builder()
            .css_classes(["toggle", "qs-profile"])
            .label(format!("{glyph} {name}"))
            .tooltip_text(id)
            .build();
        if let Some(power) = power.clone() {
            button.connect_clicked(move |_| {
                if let Err(e) = power.set_profile(id) {
                    log::warn!("quick: {e}");
                }
            });
        }
        profiles.append(&button);
        profile_buttons.push((id.to_owned(), button));
    }
    profiles.set_visible(power.as_ref().is_some_and(|p| p.has_profiles()));
    root.append(&profiles);

    // Sliders.
    let sliders = gtk::Grid::builder().css_classes(["qs-sliders"]).build();
    let mut row = 0;
    let brightness = shell.get::<Screens>().map(|screens| {
        let slider = Slider::new(1.0, power_step());
        let s = shell.clone();
        slider.connect_value(move |v, user| {
            if let (true, Some(screen)) = (user, screens.focused(&s)) {
                let now = screen.set_percent((v * 100.0).round() as i32);
                s.osd().show("光", &format!("Brightness {now}%"), Some(now as f64 / 100.0));
            }
        });
        attach_slider(&sliders, row, "光", &slider);
        row += 1;
        slider
    });
    if let Some(audio) = shell.get::<Audio>() {
        let slider = Slider::new(1.0, 0.05);
        let a = audio.clone();
        slider.connect_value(move |v, user| {
            if user && let Some(sink) = a.state().sink() {
                a.set_sink_volume(&sink.name, v);
            }
        });
        let weak = slider.downgrade();
        let render = move |state: &AudioState| {
            let Some(slider) = weak.upgrade() else { return glib::ControlFlow::Break };
            if let Some(sink) = state.sink() {
                slider.set_value(sink.volume.min(1.0));
            }
            glib::ControlFlow::Continue
        };
        render(&audio.state());
        audio.connect_changed(render);
        let mixer = gtk::Button::builder().css_classes(["icon-button"]).label("›").tooltip_text("Mixer").build();
        let s = shell.clone();
        mixer.connect_clicked(move |_| open_instead(&s, "audio"));
        attach_slider(&sliders, row, "音", &slider);
        sliders.attach(&mixer, 2, row, 1, 1);
    }
    root.append(&sliders);

    // Toggles.
    let grid = gtk::Grid::builder().css_classes(["qs-toggles"]).column_homogeneous(true).build();
    let mut toggles = Vec::new();
    let mut add = |t: Toggle| {
        let n = toggles.len() as i32;
        grid.attach(&t.button, n % 4, n / 4, 1, 1);
        let t = Rc::new(t);
        toggles.push(t.clone());
        t
    };
    // Toggles whose state has no change signal are re-read on every opening.
    let mut refresh: Vec<Rc<dyn Fn()>> = Vec::new();
    let first = add(Toggle::new("波", "Wi-Fi"));
    let focus = first.button.clone();
    wifi(first);
    bluetooth(add(Toggle::new("藍", "Bluetooth")));
    mic(add(Toggle::new("声", "Microphone")), shell);
    dnd(add(Toggle::new("静", "Do not disturb")), shell);
    refresh.push(night::toggle(add(Toggle::new("夜", "Night light")), shell));
    if glib::find_program_in_path("warp-cli").is_some() {
        refresh.push(warp(add(Toggle::new("雲", "WARP"))));
    }
    if shell.niri().backend() == Backend::Hyprland {
        refresh.push(game(add(Toggle::new("遊", "Game mode")), shell));
    }
    drop(add);
    root.append(&grid);

    // Actions.
    let actions = gtk::Box::builder().css_classes(["qs-actions"]).homogeneous(true).build();
    for (glyph, tip, what) in [
        ("撮", "Screenshot area", Action::Spawn("yamato-shot region")),
        ("録", "Record screen", Action::Spawn("yamato-record region")),
        ("色", "Colour picker", Action::Spawn("hyprpicker -a")),
        ("鍵", "Keybindings", Action::Panel("keys")),
        ("系", "System", Action::Panel("system")),
        ("錠", "Lock", Action::Spawn("yamato-lock")),
        ("電", "Session", Action::Panel("session")),
    ] {
        let button = gtk::Button::builder().css_classes(["icon-button", "qs-action", "display"]).label(glyph).tooltip_text(tip).build();
        let s = shell.clone();
        button.connect_clicked(move |_| match what {
            Action::Spawn(cmd) => {
                let _ = s.close_panel("quick");
                s.spawn(cmd);
            }
            Action::Panel(name) => open_instead(&s, name),
        });
        actions.append(&button);
    }
    root.append(&actions);

    let view = Rc::new(View { root, battery, battery_sub, profile_buttons, brightness, _toggles: toggles, open: Cell::new(false) });
    let panel = Panel::new(shell, "quick", Placement::TopRight, Reveal::Down, &view.root);

    if let Some(power) = &power {
        let weak = Rc::downgrade(&view);
        let render = move |b: &BatState| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            view.render_battery(b);
            glib::ControlFlow::Continue
        };
        render(&power.battery());
        power.connect_battery(render);
        let weak = Rc::downgrade(&view);
        let render = move |id: &str| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            for (p, button) in &view.profile_buttons {
                power::set_class(button, "on", p == id);
            }
            glib::ControlFlow::Continue
        };
        render(&power.profile());
        power.connect_profile(render);
    }
    let (opened, s) = (view.clone(), shell.clone());
    panel.connect_opened(move || {
        opened.open.set(true);
        if let (Some(slider), Some(screen)) = (&opened.brightness, s.get::<Screens>().and_then(|screens| screens.focused(&s))) {
            slider.set_value(screen.percent() as f64 / 100.0);
        }
        for r in &refresh {
            r();
        }
        focus.grab_focus();
    });
    let closed = view.clone();
    panel.connect_closed(move || closed.open.set(false));
    panel
}

#[derive(Clone, Copy)]
enum Action {
    Spawn(&'static str),
    Panel(&'static str),
}

fn power_step() -> f64 {
    power::BRIGHTNESS_STEP as f64 / 100.0
}

fn open_instead(shell: &Shell, name: &str) {
    let _ = shell.close_panel("quick");
    if let Err(e) = shell.open_panel(name) {
        log::warn!("quick: {e}");
    }
}

fn attach_slider(grid: &gtk::Grid, row: i32, glyph: &str, slider: &Slider) {
    grid.attach(&gtk::Label::builder().label(glyph).css_classes(["qs-slider-glyph", "display"]).build(), 0, row, 1, 1);
    slider.set_hexpand(true);
    grid.attach(slider, 1, row, 1, 1);
}

impl View {
    fn render_battery(&self, b: &BatState) {
        if !b.present {
            self.battery.set_label("On AC power");
            self.battery_sub.set_label("");
            self.battery_sub.set_visible(false);
            return;
        }
        self.battery.set_label(&format!("{} {:.0}%", power::BATTERY_GLYPH, b.percent));
        let rate = if b.rate > 0.1 { format!(" · {:.1} W", b.rate) } else { String::new() };
        self.battery_sub.set_label(&format!("{}{rate}", b.eta()));
        self.battery_sub.set_visible(true);
    }
}

// ---- toggles ----------------------------------------------------------------------

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn wifi(t: Rc<Toggle>) {
    t.set(false, "—");
    let proxy = Rc::new(RefCell::new(None::<gio::DBusProxy>));
    let (weak, p) = (Rc::downgrade(&t), proxy.clone());
    dbus::watch(gio::BusType::System, NM, "/org/freedesktop/NetworkManager", NM, move |nm| {
        let Some(t) = weak.upgrade() else { return };
        p.replace(Some(nm.clone()));
        let on = dbus::bool_prop(nm, "WirelessEnabled");
        let hw = dbus::bool_prop(nm, "WirelessHardwareEnabled");
        t.set(on, if hw { on_off(on) } else { "off by switch" });
    });
    t.button.connect_clicked(move |_| {
        if let Some(nm) = proxy.borrow().as_ref() {
            dbus::set_prop(nm, "WirelessEnabled", (!dbus::bool_prop(nm, "WirelessEnabled")).to_variant());
        }
    });
}

fn bluetooth(t: Rc<Toggle>) {
    t.set(false, "no adapter");
    let proxy = Rc::new(RefCell::new(None::<gio::DBusProxy>));
    let (weak, p) = (Rc::downgrade(&t), proxy.clone());
    dbus::watch(gio::BusType::System, "org.bluez", "/org/bluez/hci0", "org.bluez.Adapter1", move |a| {
        let Some(t) = weak.upgrade() else { return };
        p.replace(Some(a.clone()));
        let on = dbus::bool_prop(a, "Powered");
        t.set(on, on_off(on));
    });
    t.button.connect_clicked(move |_| {
        if let Some(a) = proxy.borrow().as_ref() {
            dbus::set_prop(a, "Powered", (!dbus::bool_prop(a, "Powered")).to_variant());
        }
    });
}

fn mic(t: Rc<Toggle>, shell: &Shell) {
    let Some(audio) = shell.get::<Audio>() else {
        return t.set(false, "no sound");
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
        match &state.source {
            Some(src) => t.set(!src.mute, on_off(!src.mute)),
            None => t.set(false, "none"),
        }
        glib::ControlFlow::Continue
    };
    render(&audio.state());
    audio.connect_changed(render);
}

fn dnd(t: Rc<Toggle>, shell: &Shell) {
    t.set(shell.dnd(), on_off(shell.dnd()));
    let s = shell.clone();
    t.button.connect_clicked(move |_| s.set_dnd(!s.dnd()));
    let weak = Rc::downgrade(&t);
    shell.connect_dnd(move |on| {
        let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
        t.set(*on, on_off(*on));
        glib::ControlFlow::Continue
    });
}

fn warp(t: Rc<Toggle>) -> Rc<dyn Fn()> {
    let weak = Rc::downgrade(&t);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let weak = weak.clone();
        run(&["warp-cli", "--accept-tos", "status"], move |ok, out| {
            let Some(t) = weak.upgrade() else { return };
            if !ok || out.contains("daemon") {
                t.set(false, "service off");
            } else {
                let on = out.contains("Connected");
                t.set(on, if on { "connected" } else { "disconnected" });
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
        if let Some(t) = weak.upgrade() {
            let on = game_mode();
            t.set(on, on_off(on));
        }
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

