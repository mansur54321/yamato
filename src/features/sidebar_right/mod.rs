//! quickshell ii's right sidebar: uptime and shell buttons, the Android-style quick
//! toggles, the notifications grouped by app, and the timer at the bottom (the
//! calendar and to-dos are the agenda panel's). Toggle layout and the timer's
//! collapsed state are kept in the state dir.

mod bottom;
mod notifs;
mod timer;
pub(crate) mod toggles;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::{glib, prelude::*};
use serde::{Deserialize, Serialize};

use crate::app::Shell;
use crate::niri::Backend;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

pub const NAME: &str = "sidebar_right";
/// ii's sidebarWidth minus the 10 px padding on each side.
const WIDTH: i32 = 440;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    toggles: Option<toggles::Layout>,
    #[serde(default)]
    collapsed: bool,
}

/// What the sidebar remembers between runs.
#[derive(Default)]
pub(crate) struct Store(RefCell<Saved>);

impl Store {
    fn path() -> PathBuf {
        util::state_dir().join("sidebar-right.json")
    }

    fn load() -> Rc<Self> {
        let saved = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Rc::new(Self(RefCell::new(saved)))
    }

    fn update(&self, f: impl FnOnce(&mut Saved)) {
        f(&mut self.0.borrow_mut());
        let json = serde_json::to_vec_pretty(&*self.0.borrow()).unwrap_or_default();
        if let Err(e) = util::write_atomic(&Self::path(), &json) {
            log::warn!("sidebar_right: saving state: {e}");
        }
    }
}

pub fn init(shell: &Shell) {
    // The timers keep running, and the pomodoro keeps notifying, while the sidebar is closed.
    let timers = timer::Timers::new(shell);
    shell.register_panel(NAME, move |shell| build(shell, &timers));
    shell.register_command(NAME, "toggle quickshell ii's right sidebar", |shell, _| {
        shell.toggle_panel(NAME).map(|()| String::new())
    });
}

/// The bar module that opens the sidebar.
pub fn button(shell: &Shell, _monitor: &gtk::gdk::Monitor) -> gtk::Widget {
    let button = gtk::Button::builder()
        .label("盤")
        .css_classes(["module", "sidebar-toggle", "display"])
        .tooltip_text("Sidebar")
        .build();
    let shell = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = shell.toggle_panel(NAME) {
            log::warn!("sidebar: {e}");
        }
    });
    button.upcast()
}

fn build(shell: &Shell, timers: &Rc<timer::Timers>) -> Panel {
    let store = Store::load();
    let quick = toggles::QuickPanel::new(shell, &store);
    let (header, uptime) = header(shell, &quick);
    let notifs = notifs::Notifs::new(shell);
    let bottom = bottom::Bottom::new(&store, timers);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["sbr"])
        .width_request(WIDTH)
        .vexpand(true)
        .build();
    content.append(&header);
    content.append(quick.root());
    content.append(notifs.root());
    content.append(bottom.root());

    let panel = Panel::new(shell, NAME, Placement::Right, Reveal::Right, &content);
    // Full height, as the left sidebar: a non-resizable window keeps its natural height.
    panel.window().set_resizable(true);
    let tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    let (t, u, q, n, b) = (tick.clone(), uptime.clone(), quick.clone(), notifs.clone(), bottom.clone());
    panel.connect_opened(move || {
        set_uptime(&u);
        q.refresh();
        n.opened();
        b.opened();
        let (u, n) = (u.clone(), n.clone());
        let id = glib::timeout_add_local(Duration::from_secs(60), move || {
            set_uptime(&u);
            n.render();
            glib::ControlFlow::Continue
        });
        if let Some(old) = t.replace(Some(id)) {
            old.remove();
        }
    });
    panel.connect_closed(move || {
        if let Some(id) = tick.take() {
            id.remove();
        }
        quick.set_edit(false);
        notifs.closed();
    });
    panel
}

/// The uptime pill on the left, ii's four buttons on the right.
fn header(shell: &Shell, quick: &Rc<toggles::QuickPanel>) -> (gtk::Box, gtk::Label) {
    let logo = gtk::Image::builder().icon_name(distro_logo()).pixel_size(25).css_classes(["sbr-logo"]).build();
    let uptime = gtk::Label::builder().css_classes(["sbr-uptime-text"]).build();
    let pill = gtk::Box::builder().css_classes(["sbr-uptime"]).valign(gtk::Align::Center).build();
    pill.append(&logo);
    pill.append(&uptime);

    let buttons = gtk::Box::builder().css_classes(["sbr-header-buttons"]).valign(gtk::Align::Center).build();
    let button = |icon: &str, tip: &str| {
        let b = gtk::Button::builder().child(&util::icon(icon)).css_classes(["sbr-header-button"]).tooltip_text(tip).build();
        buttons.append(&b);
        b
    };

    let edit = button("edit", "Edit quick toggles\nLMB to enable/disable\nRMB to toggle size\nScroll to swap position");
    let q = quick.clone();
    edit.connect_clicked(move |b| {
        let on = !q.editing();
        q.set_edit(on);
        crate::features::power::set_class(b, "on", on);
    });
    let weak = edit.downgrade();
    quick.connect_edit(move |on| {
        if let Some(b) = weak.upgrade() {
            crate::features::power::set_class(&b, "on", on);
        }
    });

    let s = shell.clone();
    let reload_tip = match shell.niri().backend() {
        crate::niri::Backend::Hyprland => "Reload Hyprland & yamato",
        crate::niri::Backend::Niri => "Reload yamato",
        crate::niri::Backend::None => "Reload",
    };
    button("restart_alt", reload_tip).connect_clicked(move |_| reload(&s));
    let s = shell.clone();
    button("settings", "Settings").connect_clicked(move |_| {
        let _ = s.close_panel(NAME);
        if let Err(e) = s.open_panel("settings") {
            log::warn!("sidebar_right: {e}");
        }
    });
    let s = shell.clone();
    button("power_settings_new", "Session").connect_clicked(move |_| {
        if let Err(e) = s.open_panel("session") {
            log::warn!("sidebar_right: {e}");
        }
    });

    let row = gtk::Box::builder().css_classes(["sbr-header"]).build();
    row.append(&pill);
    row.append(&gtk::Box::builder().hexpand(true).build());
    row.append(&buttons);
    (row, uptime)
}

/// ii reloads Hyprland and itself; yamato restarts as its systemd unit.
fn reload(shell: &Shell) {
    if util::is_test() {
        return log::info!("sidebar_right: test mode, not reloading");
    }
    if shell.niri().backend() == Backend::Hyprland
        && let Err(e) = crate::hypr::request("reload")
    {
        log::warn!("sidebar_right: hyprctl reload: {e}");
    }
    // Its own unit: under Hyprland that is yamato-desktop.service, and restarting
    // yamato.service there would start a second shell.
    if !util::restart_self() {
        log::warn!("sidebar_right: not in a systemd unit, not restarting");
    }
}

fn set_uptime(label: &gtk::Label) {
    let secs = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .unwrap_or(0.0) as u64;
    label.set_label(&format!("Up {}", uptime(secs)));
}

/// ii's format: "2d, 3h, 5m", zero parts left out, minutes when nothing else.
fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    let mut parts = Vec::new();
    if d > 0 {
        parts.push(format!("{d}d"));
    }
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 || parts.is_empty() {
        parts.push(format!("{m}m"));
    }
    parts.join(", ")
}

/// os-release's LOGO icon name, its symbolic variant when the theme has one.
fn distro_logo() -> String {
    let logo = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("LOGO=").map(|v| v.trim_matches('"').to_owned()))
        })
        .unwrap_or_else(|| "distributor-logo".into());
    let symbolic = format!("{logo}-symbolic");
    let has = gtk::gdk::Display::default()
        .map(|d| gtk::IconTheme::for_display(&d).has_icon(&symbolic))
        .unwrap_or(false);
    if has { symbolic } else { logo }
}

/// ii's SecondaryTabBar over a stack: icon and label per tab, the current one in primary.
fn subtabs(stack: &gtk::Stack, tabs: &[(&str, &str, &str)]) -> gtk::Box {
    let bar = gtk::Box::builder().css_classes(["sbr-subtabs"]).homogeneous(true).build();
    let buttons: Rc<RefCell<Vec<(String, gtk::Button)>>> = Rc::default();
    for &(name, icon, text) in tabs {
        let inner = gtk::Box::builder().halign(gtk::Align::Center).spacing(6).build();
        inner.append(&util::icon(icon));
        inner.append(&gtk::Label::new(Some(text)));
        let b = gtk::Button::builder().child(&inner).css_classes(["sbr-subtab"]).build();
        let (s, name_) = (stack.clone(), name.to_owned());
        b.connect_clicked(move |_| s.set_visible_child_name(&name_));
        bar.append(&b);
        buttons.borrow_mut().push((name.to_owned(), b));
    }
    let mark = move |stack: &gtk::Stack| {
        let current = stack.visible_child_name().map(|n| n.to_string()).unwrap_or_default();
        for (name, b) in buttons.borrow().iter() {
            crate::features::power::set_class(b, "on", *name == current);
        }
    };
    mark(stack);
    stack.connect_visible_child_name_notify(mark);
    bar
}

#[cfg(test)]
mod tests {
    use super::uptime;

    #[test]
    fn uptime_reads_like_ii() {
        assert_eq!(uptime(30), "0m");
        assert_eq!(uptime(10 * 3600 + 50 * 60), "10h, 50m");
        assert_eq!(uptime(2 * 86_400 + 3600), "2d, 1h");
    }
}
