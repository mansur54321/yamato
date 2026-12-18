//! quickshell ii's right sidebar: uptime and shell buttons, the Android-style quick
//! toggles and the timer. The bell opens grouped notifications separately (the
//! calendar and to-dos are the agenda panel's). Toggle layout and the timer's
//! collapsed state are kept in the state dir.

mod bottom;
mod notifs;
mod timer;
pub(super) use timer::Timers;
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
    shell.provide(timers.clone());
    let clock = timers.clone();
    shell.register_panel("timer", move |s| {
        let view = timer::view(&clock);
        view.set_width_request(316);
        Panel::new(s, "timer", Placement::TopRight, Reveal::Down, &view)
    });
    shell.register_panel(NAME, move |shell| build(shell, &timers));
    shell.register_command(NAME, "toggle notifications or the ii sidebar", |shell, _| {
        shell.toggle_panel(shortcut(shell)).map(|()| String::new())
    });
}

/// Super+N uses the historical IPC name on both compositors.
pub(crate) fn shortcut(shell: &Shell) -> &'static str {
    if shell.style().meta().layout() == crate::style::Layout::Ii { NAME } else { "notifications" }
}

/// The controls button on the horizontal Yamato bar.
pub fn button(shell: &Shell, _monitor: &gtk::gdk::Monitor) -> gtk::Widget {
    let button = gtk::Button::builder()
        .child(&util::icon("tune"))
        .css_classes(["module", "sidebar-toggle"])
        .tooltip_text("Управление")
        .build();
    shell.anchor_panel("instruments", &button);
    let shell = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = shell.toggle_panel("instruments") {
            log::warn!("sidebar: {e}");
        }
    });
    button.upcast()
}

fn build(shell: &Shell, timers: &Rc<timer::Timers>) -> Panel {
    let store = Store::load();
    let quick = toggles::QuickPanel::new(shell, &store);
    let (header, uptime) = header(shell, &quick);
    let bottom = bottom::Bottom::new(&store, timers);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical)
        .css_classes(["sbr"]).width_request(WIDTH).build();
    content.append(&header);
    content.append(quick.root());
    let record = gtk::Button::builder().css_classes(["sbr-header-button"]).build();
    let line = gtk::Box::builder().halign(gtk::Align::Center).spacing(8).build();
    line.append(&util::icon("videocam"));
    line.append(&gtk::Label::new(Some("Запись экрана")));
    record.set_child(Some(&line));
    util::set_pointer(&record);
    let s = shell.clone();
    record.connect_clicked(move |_| { let _ = s.open_panel("recorder"); });
    content.append(&record);
    content.append(bottom.root());

    let panel = Panel::new(shell, NAME, Placement::TopRight, Reveal::Right, &content);
    let tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    let (t, q) = (tick.clone(), quick.clone());
    panel.connect_opened(move || {
        set_uptime(&uptime);
        q.refresh();
        bottom.opened();
        let u = uptime.clone();
        let id = glib::timeout_add_local(Duration::from_secs(60), move || {
            set_uptime(&u);
            glib::ControlFlow::Continue
        });
        if let Some(old) = t.replace(Some(id)) { old.remove(); }
    });
    panel.connect_closed(move || {
        if let Some(id) = tick.take() { id.remove(); }
        quick.set_edit(false);
    });
    panel
}

/// Only opening the bell marks messages as read. Keep ii's grouped history.
pub(super) fn history(shell: &Shell) -> Panel {
    let notes = notifs::Notifs::new(shell);
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical)
        .css_classes(["sbr"]).width_request(WIDTH).vexpand(true).build();
    column.append(&gtk::Label::builder().label("Уведомления").xalign(0.).css_classes(["panel-title"]).build());
    column.append(notes.root());
    let panel = Panel::new(shell, "notifications", Placement::Right, Reveal::Right, &column);
    panel.window().set_resizable(true);
    let tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    let (n, timer) = (notes.clone(), tick.clone());
    panel.connect_opened(move || {
        n.opened();
        let list = n.clone();
        let id = glib::timeout_add_local(Duration::from_secs(60), move || {
            list.refresh_times();
            glib::ControlFlow::Continue
        });
        if let Some(old) = timer.replace(Some(id)) { old.remove(); }
    });
    let closed = notes.clone();
    panel.connect_closed(move || {
        if let Some(id) = tick.take() { id.remove(); }
        closed.closed();
    });
    panel.connect_hidden(move || notes.hidden());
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

    let edit = button("edit", "Изменить переключатели\nЩелчок — показать или скрыть\nПравая кнопка — размер\nКолесо — порядок");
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
        crate::niri::Backend::Hyprland => "Обновить Hyprland и Yamato",
        crate::niri::Backend::Niri => "Обновить Yamato",
        crate::niri::Backend::None => "Обновить",
    };
    button("restart_alt", reload_tip).connect_clicked(move |_| reload(&s));
    let s = shell.clone();
    button("settings", "Настройки").connect_clicked(move |_| {
        let _ = s.close_panel(NAME);
        if let Err(e) = s.open_panel("settings") {
            log::warn!("sidebar_right: {e}");
        }
    });
    let s = shell.clone();
    button("power_settings_new", "Сеанс").connect_clicked(move |_| {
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
    label.set_label(&format!("В работе {}", uptime(secs)));
}

/// Skip zero units but keep minutes when nothing else is present.
fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    let mut parts = Vec::new();
    if d > 0 {
        parts.push(format!("{d} д"));
    }
    if h > 0 {
        parts.push(format!("{h} ч"));
    }
    if m > 0 || parts.is_empty() {
        parts.push(format!("{m} мин"));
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
        assert_eq!(uptime(30), "0 мин");
        assert_eq!(uptime(10 * 3600 + 50 * 60), "10 ч, 50 мин");
        assert_eq!(uptime(2 * 86_400 + 3600), "2 д, 1 ч");
    }
}
