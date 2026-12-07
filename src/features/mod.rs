//! Everything the user sees in the bar and panels. Each feature owns one module:
//! `init` registers its services, commands and panels; the widget functions build
//! one bar module per monitor.

pub mod agenda;
pub mod audio;
pub mod bluetooth;
pub mod ii_bar;
pub mod keys;
pub mod media;
pub mod network;
pub mod notifications;
pub mod overlay;
pub mod overview;
pub mod paper;
pub mod scene;
pub mod power;
pub mod quick;
pub mod session;
pub mod settings;
pub mod sidebar_left;
pub mod sidebar_right;
pub mod system;
pub mod tray;
pub mod wallpaper;
pub mod weather;
pub mod winter;
pub mod workspaces;

use gtk::{gdk, prelude::*};

use crate::app::Shell;

/// Each feature's stylesheet, loaded after base.css and before the style's
/// style.css (see `style.rs`).
pub const CSS: [(&str, &str); 22] = [
    ("agenda", include_str!("agenda.css")),
    ("audio", include_str!("audio.css")),
    ("bluetooth", include_str!("bluetooth.css")),
    ("ii_bar", include_str!("ii_bar.css")),
    ("keys", include_str!("keys.css")),
    ("media", include_str!("media.css")),
    ("network", include_str!("network.css")),
    ("notifications", include_str!("notifications.css")),
    ("overlay", include_str!("overlay.css")),
    ("overview", include_str!("overview.css")),
    ("paper", include_str!("paper.css")),
    ("power", include_str!("power.css")),
    ("quick", include_str!("quick.css")),
    ("session", include_str!("session.css")),
    ("settings", include_str!("settings.css")),
    ("sidebar_left", include_str!("sidebar_left.css")),
    ("sidebar_right", include_str!("sidebar_right.css")),
    ("system", include_str!("system.css")),
    ("tray", include_str!("tray.css")),
    ("wallpaper", include_str!("wallpaper.css")),
    ("weather", include_str!("weather.css")),
    ("workspaces", include_str!("workspaces.css")),
];

pub fn init(shell: &Shell) {
    session::init(shell);
    workspaces::init(shell);
    agenda::init(shell);
    media::init(shell);
    weather::init(shell);
    tray::init(shell);
    network::init(shell);
    bluetooth::init(shell);
    settings::init(shell);
    audio::init(shell);
    notifications::init(shell);
    system::init(shell);
    power::init(shell);
    quick::init(shell);
    keys::init(shell);
    overview::init(shell);
    overlay::init(shell);
    wallpaper::init(shell);
    paper::init(shell);
    winter::init(shell);
    scene::init(shell);
    sidebar_right::init(shell);
    sidebar_left::init(shell);
    ii_bar::init(shell);
}

/// One bar module, built per monitor.
type Module = fn(&Shell, &gdk::Monitor) -> gtk::Widget;

/// `[bar]` in config.toml.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct BarConfig {
    /// Module names left out of the bar, e.g. `hide = ["rank", "next_up"]`.
    hide: Vec<String>,
    /// `"ii"`: quickshell ii's layout (features/ii_bar) instead of the list below.
    layout: String,
}

/// `[bar] layout = "ii"`: panels that ii draws differently follow it too.
pub fn ii_layout() -> bool {
    crate::config::section::<BarConfig>("bar").layout == "ii"
}

/// Fills one bar. Order here is the order on screen.
pub fn populate_bar(
    shell: &Shell,
    monitor: &gdk::Monitor,
    left: &gtk::Box,
    center: &gtk::Box,
    right: &gtk::Box,
) {
    let config = crate::config::section::<BarConfig>("bar");
    if config.layout == "ii" {
        return ii_bar::populate(shell, monitor, left, center, right);
    }
    let hide = config.hide;
    let sections: [(&gtk::Box, &[(&str, Module)]); 3] = [
        (
            left,
            &[
                ("style_badge", session::style_badge),
                ("workspaces", workspaces::workspaces),
                ("title", workspaces::title),
            ],
        ),
        (center, &[("clock", agenda::clock)]),
        (
            right,
            &[
                ("recording", quick::recording),
                ("next_up", agenda::next_up),
                ("media", media::media),
                ("weather", weather::weather),
                ("tray", tray::tray),
                ("resources", system::resources),
                ("keyboard", workspaces::keyboard),
                ("vpn", network::vpn),
                ("network", network::network),
                ("volume", audio::volume),
                ("battery", power::battery),
                ("notifications", notifications::indicator),
                ("rank", agenda::rank),
                ("sidebar", sidebar_right::button),
            ],
        ),
    ];
    for (section, modules) in sections {
        for (name, build) in modules {
            if !hide.iter().any(|h| h == name) {
                section.append(&build(shell, monitor));
            }
        }
    }
}

/// The wheel over the bar, outside the modules that have a wheel of their own:
/// brightness over the left half, volume over the right one, as on ii's bar.
pub fn bar_wheel(shell: &Shell, monitor: &gdk::Monitor, bar: &impl IsA<gtk::Widget>) {
    const BRIGHTNESS_STEP: i32 = 5;
    if ii_layout() {
        return;
    }
    let (shell, output, weak) = (shell.clone(), monitor.connector(), bar.downgrade());
    // A scroll event carries no position: the pointer's last one is kept.
    let pointer = std::rc::Rc::new(std::cell::Cell::new(f64::MAX));
    let motion = gtk::EventControllerMotion::new();
    let at = pointer.clone();
    motion.connect_motion(move |_, x, _| at.set(x));
    let at = pointer.clone();
    motion.connect_enter(move |_, x, _| at.set(x));
    bar.add_controller(motion);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let carry = std::cell::Cell::new(0.0);
    scroll.connect_scroll(move |_, _, dy| {
        let (whole, rest) = workspaces::notches(carry.get(), dy);
        carry.set(rest);
        let Some(bar) = weak.upgrade() else { return gtk::glib::Propagation::Proceed };
        if whole == 0 {
            return gtk::glib::Propagation::Stop;
        }
        if pointer.get() < f64::from(bar.width()) / 2.0 {
            let screen = shell.get::<power::Screens>().zip(output.as_deref()).and_then(|(s, o)| s.for_output(o));
            if let Some(screen) = screen {
                let now = screen.set_percent(screen.percent() - whole * BRIGHTNESS_STEP);
                shell.osd().show("光", &format!("Brightness {now}%"), Some(f64::from(now) / 100.0));
            }
        } else {
            audio::wheel(&shell, -whole);
        }
        gtk::glib::Propagation::Stop
    });
    bar.add_controller(scroll);
}
