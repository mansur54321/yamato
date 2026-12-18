//! A left workspace rail, a dashboard below application windows and a
//! compact system drawer. The split bar shares the marker and status controls.

pub(super) mod desktop;
pub(super) mod frames;
pub(super) mod stations;

use chrono::{Local, Timelike};
use gtk::{gdk, glib, prelude::*};
use std::rc::Rc;

use super::{
    agenda::Ticker,
    audio::{self, pulse::Audio},
    media::mpris::{Media, Status},
    network::{Link, Network, Status as NetworkStatus},
    notifications::Notifications,
    power::{Power, set_class},
    quick,
    system::Stats,
    workspaces,
};
use crate::app::Shell;
use crate::util;
use crate::widgets::Meter;

pub use desktop::{desktop, desktop_content, margin};

pub fn init(shell: &Shell) {
    frames::init(shell);
}

fn column(class: &str) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build()
}

fn toggle(shell: &Shell, panel: &str) {
    if let Err(e) = shell.toggle_panel(panel) {
        log::warn!("rail: {e}");
    }
}

fn button(shell: &Shell, panel: &'static str, tip: &str, child: &impl IsA<gtk::Widget>) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["rail-button"]).child(child).tooltip_text(tip).build();
    util::set_pointer(&b);
    shell.anchor_panel(panel, &b);
    let s = shell.clone();
    util::on_press(&b, move || toggle(&s, panel));
    b
}

pub(super) fn secondary(widget: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(move |_, _, _, _| f());
    widget.add_controller(click);
}

pub(super) fn wallpaper_hint(shell: &Shell) -> &'static str {
    if shell.niri().backend() == crate::niri::Backend::Hyprland { t!("Wallpaper  ·  Ctrl+Super+T") } else { t!("Wallpaper") }
}

pub(super) fn workspace_strip(shell: &Shell, monitor: &gdk::Monitor, horizontal: bool) -> gtk::Widget {
    let stops = stations::build(shell, monitor, horizontal);
    frames::attach(shell, monitor, &stops);
    let s = shell.clone();
    secondary(&stops, move || {
        let _ = s.run_command(&["overview".into(), "workspaces".into()]);
    });
    if horizontal && monitor.geometry().width() >= 1280 {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&stops.signature(shell));
        row.append(&stops);
        return row.upcast();
    }
    stops.upcast()
}

pub fn build(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let cfg: super::BarConfig = crate::config::section("bar");
    let enabled = |name: &str| !cfg.hide.iter().any(|s| s == name);
    let root = column("rail");
    let head = column("rail-head");
    let logo = gtk::Box::builder().css_classes(["swift"]).build();
    let launch = button(shell, "overview", t!("Applications  ·  Super+D\nRight click — styles"), &logo);
    launch.add_css_class("rail-brand");
    let s = shell.clone();
    secondary(&launch, move || toggle(&s, "styles"));
    shell.anchor_panel("styles", &launch);
    head.append(&launch);
    if enabled("clock") {
        let time = gtk::Label::builder().css_classes(["rail-clock"]).justify(gtk::Justification::Center).build();
        let tick = time.downgrade();
        let update = move |at: &chrono::DateTime<Local>| {
            let Some(time) = tick.upgrade() else { return glib::ControlFlow::Break };
            time.set_label(&format!("{:02}\n{:02}", at.hour(), at.minute()));
            glib::ControlFlow::Continue
        };
        update(&Local::now());
        if let Some(ticker) = shell.get::<Ticker>() {
            ticker.connect(update);
        }
        head.append(&button(shell, "agenda", t!("Calendar and tasks"), &time));
    }
    if enabled("weather") {
        let weather = desktop::weather(shell, false);
        head.append(&button(shell, "weather", t!("Weather forecast"), &weather));
    }
    if enabled("recording") {
        head.append(&quick::recording(shell, monitor));
    }
    head.append(&button(shell, "wallpaper", wallpaper_hint(shell), &util::icon("wallpaper")));
    root.append(&head);
    let middle = column("rail-middle");
    middle.set_vexpand(true);
    if enabled("workspaces") {
        let stops = workspace_strip(shell, monitor, false);
        stops.set_vexpand(true);
        stops.set_valign(gtk::Align::Center);
        middle.append(&stops);
    }
    root.append(&middle);
    let tail = column("rail-tail");
    if enabled("media") {
        let icon = util::icon("headphones");
        let b = button(shell, "media", t!("Player  ·  Super+M\nRight click — pause"), &icon);
        if let Some(media) = shell.get::<Media>() {
            let s = media.clone();
            secondary(&b, move || s.play_pause());
            let weak = icon.downgrade();
            let update = move |m: &Media| {
                let Some(icon) = weak.upgrade() else { return glib::ControlFlow::Break };
                let playing = m.active().is_some_and(|p| p.status == Status::Playing);
                icon.set_label(if playing { "graphic_eq" } else { "headphones" });
                set_class(&icon, "accent", playing);
                glib::ControlFlow::Continue
            };
            update(&media);
            media.connect_changed(update);
        }
        tail.append(&b);
    }
    if enabled("resources") {
        tail.append(&gauges(shell));
    }
    if enabled("keyboard") {
        let layout = workspaces::keyboard(shell, monitor);
        util::set_pointer(&layout);
        tail.append(&layout);
    }
    if enabled("network") {
        tail.append(&net_button(shell));
    }
    if enabled("volume") {
        tail.append(&sound_button(shell));
    }
    if enabled("updates") {
        tail.append(&super::ii_bar::afk::island(shell, monitor));
    }
    if enabled("notifications") {
        tail.append(&bell(shell));
    }
    if enabled("battery")
        && let Some(power) = shell.get::<Power>()
    {
        let text = gtk::Label::builder().css_classes(["rail-charge"]).build();
        let b = button(shell, "energy", t!("Power"), &text);
        let weak = b.downgrade();
        let update = move |state: &super::power::BatState| {
            let Some(b) = weak.upgrade() else { return glib::ControlFlow::Break };
            b.set_visible(state.present);
            text.set_label(&format!("{:.0}%", state.percent));
            glib::ControlFlow::Continue
        };
        update(&power.battery());
        power.connect_battery(update);
        tail.append(&b);
    }
    let controls = button(shell, "instruments", t!("Controls and tray · right click — session"), &util::icon("tune"));
    controls.add_css_class("rail-controls");
    let s = shell.clone();
    secondary(&controls, move || toggle(&s, "session"));
    tail.append(&controls);
    root.append(&tail);
    let size = root.downgrade();
    let geometry = move |m: &gdk::Monitor| {
        if let Some(root) = size.upgrade() {
            set_class(&root, "compact", m.geometry().height() < 950);
        }
    };
    geometry(monitor);
    let signal = std::cell::RefCell::new(Some(monitor.connect_geometry_notify(geometry)));
    let m = monitor.clone();
    root.connect_destroy(move |_| {
        if let Some(id) = signal.take() { m.disconnect(id); }
    });
    root.upcast()
}

pub(super) fn net_button(shell: &Shell) -> gtk::Button {
    let icon = util::icon("lan");
    let b = button(shell, "network", t!("Network"), &icon);
    if let Some(network) = shell.get::<Network>() {
        let weak = icon.downgrade();
        network.subscribe(move |state| {
            let Some(icon) = weak.upgrade() else { return glib::ControlFlow::Break };
            let vpn = state.tunnels().next().is_some();
            let wifi = state.primary.as_ref().is_some_and(|p| matches!(p.link, Link::Wifi { .. }));
            icon.set_label(match state.status() {
                NetworkStatus::Offline => "signal_wifi_off",
                NetworkStatus::Connecting => "sync",
                NetworkStatus::Limited => "wifi_off",
                NetworkStatus::Online if vpn => "vpn_lock",
                NetworkStatus::Online if wifi => "wifi",
                NetworkStatus::Online => "lan",
            });
            set_class(&icon, "secured", vpn);
            glib::ControlFlow::Continue
        });
    }
    b
}

pub(super) fn sound_button(shell: &Shell) -> gtk::Button {
    let icon = util::icon("volume_up");
    let b = button(shell, "audio", t!("Volume · scroll to adjust\nRight click — mute"), &icon);
    let s = shell.clone();
    workspaces::on_scroll_steps(&b, move |step| audio::wheel(&s, -step));
    let s = shell.clone();
    secondary(&b, move || {
        let _ = s.run_command(&["volume".into(), "toggle".into()]);
    });
    if let Some(audio) = shell.get::<Audio>() {
        let weak = icon.downgrade();
        let update = move |state: &audio::pulse::AudioState| {
            let Some(icon) = weak.upgrade() else { return glib::ControlFlow::Break };
            let sink = state.sink();
            let muted = sink.is_none_or(|d| d.mute || d.volume < 0.001);
            icon.set_label(if muted {
                "volume_off"
            } else if sink.is_some_and(|d| d.volume < 0.5) {
                "volume_down"
            } else {
                "volume_up"
            });
            set_class(&icon, "muted", muted);
            glib::ControlFlow::Continue
        };
        update(&audio.state());
        audio.connect_changed(update);
    }
    b
}

pub(super) fn bell(shell: &Shell) -> gtk::Button {
    let icon = util::icon("notifications");
    let badge = gtk::Label::builder()
        .css_classes(["rail-unread"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .visible(false)
        .can_target(false)
        .build();
    let body = gtk::Overlay::builder().child(&icon).build();
    body.add_overlay(&badge);
    let button = button(shell, "notifications", t!("Notifications  ·  Super+N\nRight click — do not disturb"), &body);
    let s = shell.clone();
    secondary(&button, move || s.set_dnd(!s.dnd()));
    let weak = icon.downgrade();
    shell.connect_dnd(move |quiet| {
        let Some(icon) = weak.upgrade() else { return glib::ControlFlow::Break };
        icon.set_label(if *quiet { "notifications_off" } else { "notifications" });
        glib::ControlFlow::Continue
    });
    if shell.dnd() {
        icon.set_label("notifications_off");
    }
    if let Some(service) = shell.get::<Notifications>() {
        let weak = badge.downgrade();
        let s = Rc::downgrade(&service);
        let update = move || {
            let (Some(badge), Some(service)) = (weak.upgrade(), s.upgrade()) else { return glib::ControlFlow::Break };
            let n = service.unread();
            badge.set_visible(n > 0);
            let text = if n > 99 { "99+".to_owned() } else { n.to_string() };
            badge.set_label(&text);
            glib::ControlFlow::Continue
        };
        update();
        service.subscribe(move |_| update());
    }
    button
}

pub(super) fn gauges(shell: &Shell) -> gtk::Button {
    let rack = column("rack");
    rack.set_halign(gtk::Align::Center);
    rack.set_valign(gtk::Align::Center);
    let meters = ["cpu", "gpu", "ram"].map(|class| {
        let meter = Meter::new();
        meter.add_css_class(class);
        rack.append(&meter);
        meter
    });
    let tip = if shell.niri().backend() == crate::niri::Backend::Hyprland { t!("System load  ·  Super+B") } else { t!("System load") };
    let b = button(shell, "system", tip, &rack);
    if let Some(stats) = shell.get::<Stats>() {
        let stats_tip = stats.clone();
        b.set_has_tooltip(true);
        b.connect_query_tooltip(move |_, _, _, _, tip| {
            let sample = stats_tip.load();
            let mem = sample.mem.used as f64 / sample.mem.total.max(1) as f64;
            tip.set_text(Some(&format!(
                "CPU {:.0}%   GPU {}   RAM {:.0}%",
                sample.cpu,
                sample.gpu.map_or_else(|| "—".into(), |v| format!("{v:.0}%")),
                mem * 100.0
            )));
            true
        });
        let weak = b.downgrade();
        let render = move |sample: &super::system::Load| {
            let Some(_b) = weak.upgrade() else { return glib::ControlFlow::Break };
            let mem = sample.mem.used as f64 / sample.mem.total.max(1) as f64;
            meters[0].set_fraction(sample.cpu / 100.0);
            if meters[1].is_visible() != sample.gpu.is_some() {
                meters[1].set_visible(sample.gpu.is_some());
            }
            meters[1].set_fraction(sample.gpu.unwrap_or(0.0) / 100.0);
            meters[2].set_fraction(mem);
            glib::ControlFlow::Continue
        };
        render(&stats.load());
        stats.connect(render);
    }
    b
}

