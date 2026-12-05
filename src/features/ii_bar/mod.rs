//! The bar laid out as quickshell ii's BarContent (`[bar] layout = "ii"`): a left
//! area (sidebar button, active window; wheel = brightness), the centre groups
//! (resources + media, workspaces, clock + utilities, net speed, weather, a cat
//! when the style wants one) and a right area (tray, indicators; wheel = volume).
//! Sizes follow ii's QML.

mod afk;
mod cat;
mod clipped;
mod toys;
mod vpn;
mod workspaces;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Local;
use gtk::{gdk, glib, pango, prelude::*};
use gtk4_layer_shell::LayerShell;

use crate::app::Shell;
use crate::features::agenda::Ticker;
use crate::features::audio::pulse::Audio;
use crate::features::bluetooth::Bluetooth;
use crate::features::media::mpris::{Media, Status as PlayStatus};
use crate::features::network::{Link, Network, Status as NetStatus};
use crate::features::notifications::{Event, Notifications};
use crate::features::power::{Power, Screens};
use crate::features::system::{Stats, stats};
use crate::features::weather::Weather;
use crate::{niri, util};
use clipped::{Clipped, Spark};
pub use workspaces::SuperNumbers;

/// ii's brightness wheel step, in percent.
const BRIGHTNESS_STEP: i32 = 5;
/// The active window's name fills the room left of the centre and is cut to fit;
/// this is all it insists on, so on a narrow monitor it gives way first and the
/// right side stays on screen however wide the centre grows.
const WINDOW_NAME_MIN: i32 = 80;

pub fn init(shell: &Shell) {
    workspaces::init(shell);
}

pub fn populate(shell: &Shell, monitor: &gdk::Monitor, left: &gtk::Box, center: &gtk::Box, right: &gtk::Box) {
    // The CenterBox is created after this; mark it so the style can float it.
    left.connect_realize(|left| {
        if let Some(bar) = left.parent() {
            bar.add_css_class("ii-bar");
        }
    });
    left.set_hexpand(true);
    right.set_hexpand(true);
    left.append(&left_area(shell, monitor));
    center.add_css_class("ii-center");
    let sys = group(&[&resources(shell), &media(shell)], Some(360));
    sys.add_css_class("ii-g-sys");
    center.append(&sys);
    let ws = group(&[&workspaces::workspaces(shell, monitor)], None);
    ws.add_css_class("ii-ws-group");
    center.append(&ws);
    center.append(&clock_group(shell, monitor));
    let net = group(&[&net_speed()], Some(190));
    net.add_css_class("ii-g-net");
    center.append(&net);
    let weather = weather(shell);
    weather.add_css_class("ii-g-weather");
    center.append(&weather);
    let cat = cat::cat(shell, monitor, |face| group(&[face], None));
    cat.add_css_class("ii-g-cat");
    center.append(&cat);
    let style = group(&[&crate::features::session::style_badge(shell, monitor)], None);
    style.add_css_class("ii-g-style");
    center.append(&style);
    right.append(&right_area(shell, monitor));
}

/// BarGroup: a layer1 rounded box, 32 px tall inside the 40 px row.
fn group(children: &[&gtk::Widget], width: Option<i32>) -> gtk::Box {
    // Not expanding even when a child does, so the centre stays its natural width.
    let group = gtk::Box::builder()
        .css_classes(["ii-group"])
        .spacing(4)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .build();
    if let Some(width) = width {
        group.set_width_request(width);
    }
    for child in children {
        group.append(*child);
    }
    group
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on { widget.add_css_class(class) } else { widget.remove_css_class(class) }
}

fn icon(name: &str, class: &str) -> gtk::Label {
    let label = util::icon(name);
    label.add_css_class(class);
    label
}

/// A primary press on `area` that did not land on a button or on `skip`. Press,
/// not click, for the same reason as util::on_press.
fn on_area_press(area: &impl IsA<gtk::Widget>, skip: Option<gtk::Widget>, f: impl Fn() + 'static) {
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
    click.connect_pressed(move |g, _, x, y| {
        let Some(widget) = g.widget() else { return };
        let mut picked = widget.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(w) = picked {
            if w == widget {
                break;
            }
            if w.is::<gtk::Button>() || skip.as_ref() == Some(&w) {
                return;
            }
            picked = w.parent();
        }
        f();
    });
    area.add_controller(click);
}

/// Hover reveals the hint and marks the area `hovered` (ii lights the side button).
fn on_hover(area: &impl IsA<gtk::Widget>, f: impl Fn(bool) + 'static) {
    let motion = gtk::EventControllerMotion::new();
    let f = Rc::new(f);
    let g = f.clone();
    motion.connect_enter(move |_, _, _| g(true));
    motion.connect_leave(move |_| f(false));
    area.add_controller(motion);
}

/// ScrollHint.qml: arrows around an icon at the area's outer edge.
fn scroll_hint(name: &str, tooltip: &str, halign: gtk::Align) -> gtk::Revealer {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["ii-scroll-hint"]).build();
    for glyph in ["keyboard_arrow_up", name, "keyboard_arrow_down"] {
        column.append(&util::icon(glyph));
    }
    column.set_tooltip_text(Some(tooltip));
    gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&column)
        .halign(halign)
        .valign(gtk::Align::Center)
        .can_target(false)
        .build()
}

/// Runs `f` with whether the panel `name` is shown while `owner` lives, disconnecting
/// handlers automatically when a bar is destroyed on monitor hotplug / rebuild.
fn watch_panel(shell: &Shell, owner: &impl IsA<gtk::Widget>, name: &str, f: impl Fn(bool) + 'static) {
    let namespace = format!("yamato-{name}");
    let f = Rc::new(f);
    let owner_weak = owner.as_ref().downgrade();
    let hook = {
        let (f, owner_weak) = (f.clone(), owner_weak.clone());
        move |window: &gtk::Window| {
            if owner_weak.upgrade().is_none() || window.namespace().as_deref() != Some(namespace.as_str()) {
                return;
            }
            f(window.is_visible());
            let (f, ow) = (f.clone(), owner_weak.clone());
            let id_slot = Rc::new(std::cell::RefCell::new(None::<glib::SignalHandlerId>));
            let slot = id_slot.clone();
            let id = window.connect_visible_notify(move |w| {
                if ow.upgrade().is_none() {
                    if let Some(id) = slot.borrow_mut().take() {
                        w.disconnect(id);
                    }
                    return;
                }
                f(w.is_visible());
            });
            id_slot.replace(Some(id));
        }
    };
    let hook = Rc::new(hook);
    for window in shell.app().windows() {
        hook(&window);
    }
    let id_slot = Rc::new(std::cell::RefCell::new(None::<glib::SignalHandlerId>));
    let slot = id_slot.clone();
    let id = shell.app().connect_window_added(move |app, window| {
        if owner_weak.upgrade().is_none() {
            if let Some(id) = slot.borrow_mut().take() {
                app.disconnect(id);
            }
            return;
        }
        // The namespace is set right after the window is created.
        let (hook, window) = (hook.clone(), window.clone());
        glib::idle_add_local_once(move || hook(&window));
    });
    id_slot.replace(Some(id));
}

// ---- left area -------------------------------------------------------------

fn left_area(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let spark = Spark::new(20);
    let button = gtk::Box::builder()
        .css_classes(["ii-side-button"])
        .valign(gtk::Align::Center)
        .build();
    button.append(&spark);

    let app = gtk::Image::builder()
        .css_classes(["ii-window-app"])
        .pixel_size(20)
        .valign(gtk::Align::Center)
        .icon_name("video-display-symbolic")
        .build();
    let title = gtk::Label::builder()
        .css_classes(["ii-window-title"])
        .xalign(0.0)
        .hexpand(true)
        .max_width_chars(1)
        .ellipsize(pango::EllipsizeMode::End)
        .label("Workspace 1")
        .build();
    let column = gtk::Box::builder()
        .spacing(8)
        .css_classes(["ii-active-window"])
        .valign(gtk::Align::Center)
        .margin_start(10)
        .margin_end(23)
        .build();
    column.append(&app);
    column.append(&title);
    column.set_width_request(WINDOW_NAME_MIN);

    let row = gtk::Box::builder().build();
    row.append(&button);
    row.append(&column);
    let hint = scroll_hint("light_mode", "Scroll to change brightness", gtk::Align::Start);
    let area = gtk::Overlay::builder().css_classes(["ii-left-area"]).child(&row).hexpand(true).build();
    area.add_overlay(&hint);

    let b = button.clone();
    on_hover(&area, move |on| {
        hint.set_reveal_child(on);
        set_class(&b, "hovered", on);
    });
    let b = button.downgrade();
    watch_panel(shell, &button, "sidebar_left", move |open| {
        if let Some(b) = b.upgrade() {
            set_class(&b, "toggled", open);
        }
    });
    let s = shell.clone();
    on_area_press(&area, None, move || {
        let _ = s.toggle_panel("sidebar_left");
    });
    let s = shell.clone();
    let output = monitor.connector();
    super::workspaces::on_scroll_steps(&area, move |step| {
        let Some(screen) = s.get::<Screens>().zip(output.as_deref()).and_then(|(screens, o)| screens.for_output(o)) else { return };
        let now = screen.set_percent(screen.percent() - step * BRIGHTNESS_STEP);
        s.osd().show("光", &format!("Brightness {now}%"), Some(f64::from(now) / 100.0));
    });

    if let Some(output) = monitor.connector() {
        let s = shell.clone();
        let weak = column.downgrade();
        let update = move || {
            let state = s.niri().state();
            let ws = niri::workspaces_on(&state, &output).into_iter().find(|w| w.is_active).map_or(1, |w| w.idx);
            match niri::active_window_on(&state, &output) {
                Some(w) => {
                    match w.app_id.as_deref().filter(|a| !a.is_empty()) {
                        Some(class) => {
                            app.set_from_gicon(&workspaces::app_icon(class));
                            app.set_tooltip_text(Some(class));
                        }
                        None => {
                            app.set_icon_name(Some("video-display-symbolic"));
                            app.set_tooltip_text(None);
                        }
                    }
                    let fallback = format!("Workspace {ws}");
                    title.set_label(w.title.as_deref().filter(|t| !t.is_empty()).unwrap_or(&fallback));
                }
                None => {
                    app.set_icon_name(Some("video-display-symbolic"));
                    app.set_tooltip_text(None);
                    title.set_label(&format!("Workspace {ws}"));
                }
            }
        };
        update();
        shell.niri().subscribe(move |changed| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if changed.windows || changed.workspaces {
                update();
            }
            glib::ControlFlow::Continue
        });
    }
    area.upcast()
}

// ---- resources and media ---------------------------------------------------

fn resources(shell: &Shell) -> gtk::Widget {
    let row = gtk::Box::builder().css_classes(["ii-resources"]).spacing(6).build();
    let Some(stats) = shell.get::<Stats>() else {
        row.set_visible(false);
        return row.upcast();
    };
    util::set_pointer(&row);
    shell.anchor_panel("system", &row);
    let s = shell.clone();
    util::on_press(&row, move || {
        let _ = s.toggle_panel("system");
    });
    // (icon, warning threshold %) as in Resources.qml.
    let items: Vec<(Clipped, gtk::Label, f64)> = [("memory", 95.0), ("swap_horiz", 85.0), ("planner_review", 90.0)]
        .into_iter()
        .map(|(name, hot)| {
            let ring = Clipped::ring(20, &icon(name, "fill"));
            ring.add_css_class("ii-res-ring");
            ring.add_css_class(&format!("ii-res-{name}"));
            let value = gtk::Label::builder().css_classes(["ii-res-value"]).width_chars(3).xalign(0.5).build();
            let item = gtk::Box::builder().spacing(2).build();
            item.append(&ring);
            item.append(&value);
            row.append(&item);
            (ring, value, hot)
        })
        .collect();
    let weak = row.downgrade();
    let update = move |load: &crate::features::system::Load| {
        let Some(row) = weak.upgrade() else { return glib::ControlFlow::Break };
        let pct = |part: u64, whole: u64| if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 };
        let m = load.mem;
        let values = [pct(m.used, m.total), pct(m.swap_used, m.swap_total), load.cpu];
        for ((ring, label, hot), v) in items.iter().zip(values) {
            ring.set_fraction(v / 100.0);
            set_class(ring, "hot", v >= *hot);
            label.set_label(&format!("{}", v.round() as i64));
        }
        row.set_tooltip_text(Some(&format!(
            "Memory: {} / {}\nSwap: {} / {}\nCPU: {:.0}%",
            stats::size(m.used),
            stats::size(m.total),
            stats::size(m.swap_used),
            stats::size(m.swap_total),
            load.cpu
        )));
        glib::ControlFlow::Continue
    };
    update(&stats.load());
    stats.connect(update);
    row.upcast()
}

fn media(shell: &Shell) -> gtk::Widget {
    let glyph = icon("music_note", "fill");
    let ring = Clipped::ring(20, &glyph);
    ring.add_css_class("ii-media-ring");
    let text = gtk::Label::builder()
        .css_classes(["ii-media-text"])
        .hexpand(true)
        .max_width_chars(1)
        .ellipsize(pango::EllipsizeMode::End)
        .visible(false)
        .build();
    let row = gtk::Box::builder().css_classes(["ii-media"]).spacing(4).hexpand(true).build();
    row.append(&ring);
    row.append(&text);
    let Some(media) = shell.get::<Media>() else {
        return row.upcast();
    };

    let click = gtk::GestureClick::builder().button(0).build();
    let (m, s) = (media.clone(), shell.clone());
    click.connect_pressed(move |g, _, _, _| match g.current_button() {
        gdk::BUTTON_PRIMARY => {
            let _ = s.toggle_panel("media");
        }
        gdk::BUTTON_MIDDLE => m.play_pause(),
        gdk::BUTTON_SECONDARY | 9 => m.next(),
        8 => m.previous(),
        _ => {}
    });
    row.add_controller(click);

    let weak = row.downgrade();
    let play_timer = Rc::new(std::cell::RefCell::new(None::<glib::SourceId>));
    let update = Rc::new({
        let (weak, play_timer) = (weak.clone(), play_timer.clone());
        move |media: &Media| {
            if weak.upgrade().is_none() {
                if let Some(id) = play_timer.take() {
                    id.remove();
                }
                return glib::ControlFlow::Break;
            }
            let playing = match media.active() {
                Some(p) => {
                    let line = if p.artist.is_empty() { p.title.clone() } else { format!("{} • {}", p.title, p.artist) };
                    if text.label() != line {
                        text.set_label(&line);
                    }
                    text.set_visible(!line.is_empty());
                    let g = if p.status == PlayStatus::Playing { "pause" } else { "music_note" };
                    if glyph.label() != g {
                        glyph.set_label(g);
                    }
                    ring.set_fraction(if p.length_us > 0 { p.position() as f64 / p.length_us as f64 } else { 0.0 });
                    p.status == PlayStatus::Playing
                }
                None => {
                    text.set_visible(false);
                    if glyph.label() != "music_note" {
                        glyph.set_label("music_note");
                    }
                    ring.set_fraction(0.0);
                    false
                }
            };
            if !playing
                && let Some(id) = play_timer.take()
            {
                id.remove();
            }
            glib::ControlFlow::Continue
        }
    });
    let ensure_timer = {
        let (media, update, weak, play_timer) = (media.clone(), update.clone(), weak.clone(), play_timer.clone());
        move || {
            let playing = media.active().is_some_and(|p| p.status == PlayStatus::Playing);
            if playing && play_timer.borrow().is_none() {
                let (m, u, w, slot) = (media.clone(), update.clone(), weak.clone(), play_timer.clone());
                let id = glib::timeout_add_seconds_local(1, move || {
                    if w.upgrade().is_none() || !m.active().is_some_and(|p| p.status == PlayStatus::Playing) {
                        slot.take();
                        return glib::ControlFlow::Break;
                    }
                    u(&m)
                });
                play_timer.replace(Some(id));
            }
        }
    };
    update(&media);
    ensure_timer();
    let u = update.clone();
    media.connect_changed(move |m| {
        let flow = u(m);
        if flow.is_continue() {
            ensure_timer();
        }
        flow
    });
    row.upcast()
}

// ---- clock, utilities, battery, vpn ----------------------------------------

fn clock_group(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Box {
    let time = gtk::Label::builder().css_classes(["ii-clock-time"]).build();
    let date = gtk::Label::builder().css_classes(["ii-clock-date"]).build();
    let clock = gtk::Box::builder().css_classes(["ii-clock"]).spacing(4).build();
    clock.append(&time);
    clock.append(&gtk::Label::builder().label("•").css_classes(["ii-clock-date"]).build());
    clock.append(&date);
    let tick = {
        let (time, date, clock) = (time.downgrade(), date.downgrade(), clock.downgrade());
        move || {
            let (Some(time), Some(date), Some(clock)) = (time.upgrade(), date.upgrade(), clock.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let now = Local::now();
            time.set_label(&now.format("%H:%M").to_string());
            date.set_label(&now.format("%d.%m").to_string());
            clock.set_tooltip_text(Some(&now.format("%A, %d %B %Y").to_string()));
            glib::ControlFlow::Continue
        }
    };
    tick();
    // Subscribe to the minute-aligned ticker instead of waking every second for HH:MM.
    if let Some(ticker) = shell.get::<Ticker>() {
        ticker.connect(move |_| tick());
    } else {
        glib::timeout_add_seconds_local(60, tick);
    }

    // The next event or timed task, shown only when one is within three hours.
    let next = crate::features::agenda::next_up(shell, monitor);
    let group = group(&[clock.upcast_ref(), &next, &mic_button(shell), &battery(shell), &vpn::vpn()], None);
    group.add_css_class("ii-g-clock");
    // The agenda drops under the clock; notifications stay on the right side.
    let s = shell.clone();
    on_area_press(&group, None, move || {
        let _ = s.toggle_panel("agenda");
    });
    group
}

fn mic_button(shell: &Shell) -> gtk::Widget {
    let glyph = util::icon("mic");
    let button = gtk::Button::builder().css_classes(["ii-util-button"]).child(&glyph).valign(gtk::Align::Center).build();
    let utils = gtk::Box::builder().css_classes(["ii-utils"]).spacing(4).build();
    utils.append(&button);
    if let Some(audio) = shell.get::<Audio>() {
        let a = audio.clone();
        button.connect_clicked(move |_| {
            let state = a.state();
            if let Some(src) = state.source.as_ref() {
                a.set_source_mute(!src.mute);
            }
        });
        let weak = glyph.downgrade();
        let update = move |muted: bool| weak.upgrade().inspect(|g| g.set_label(if muted { "mic_off" } else { "mic" })).is_some();
        update(audio.state().source.as_ref().is_some_and(|s| s.mute));
        audio.connect_changed(move |state| {
            if update(state.source.as_ref().is_some_and(|s| s.mute)) { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }
    utils.upcast()
}

fn battery(shell: &Shell) -> gtk::Widget {
    let bolt = icon("bolt", "fill");
    bolt.add_css_class("ii-bat-bolt");
    let text = gtk::Label::builder().css_classes(["ii-bat-text"]).build();
    // The side margins keep "100" clear of the pill's round ends.
    let content = gtk::Box::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).margin_start(3).margin_end(3).build();
    content.append(&bolt);
    content.append(&text);
    let pill = Clipped::pill(30, 18, &content);
    pill.add_css_class("ii-battery");
    pill.set_visible(false);
    let Some(power) = shell.get::<Power>() else { return pill.upcast() };
    let weak = pill.downgrade();
    let update = move |b: &crate::features::power::BatState| {
        let Some(pill) = weak.upgrade() else { return glib::ControlFlow::Break };
        pill.set_visible(b.present);
        let pct = b.percent.round() as i64;
        pill.set_fraction(b.percent / 100.0);
        text.set_label(&pct.to_string());
        set_class(&text, "long", pct >= 100);
        bolt.set_visible(b.charging() && pct < 100);
        set_class(&pill, "low", pct <= 20 && !b.charging());
        let watts = match b.rate {
            w if w < 0.05 => String::new(),
            w if b.charging() => format!("\nCharging: {w:.1} W"),
            w => format!("\nDischarging: {w:.1} W"),
        };
        pill.set_tooltip_text(Some(&format!("Battery {pct}% · {}{watts}", b.eta())));
        glib::ControlFlow::Continue
    };
    update(&power.battery());
    power.connect_battery(update);
    pill.upcast()
}

// ---- net speed and weather -------------------------------------------------

/// At most ten characters ("999.9 KB/s"): the unit steps up at 1000, not 1024.
fn speed(bps: f64) -> String {
    const K: f64 = 1024.0;
    match bps {
        b if b < 1000.0 => format!("{b:.0} B/s"),
        b if b < 1000.0 * K => format!("{:.1} KB/s", b / K),
        b if b < 1000.0 * K * K => format!("{:.1} MB/s", b / K / K),
        b => format!("{:.2} GB/s", b / K / K / K),
    }
}

fn net_speed() -> gtk::Widget {
    // Fixed-width, right-aligned labels so the bar does not shift as rates change.
    let label = || {
        gtk::Label::builder()
            .css_classes(["ii-net-text"])
            .label("0 B/s")
            .width_chars(10)
            .xalign(1.0)
            .build()
    };
    let (down, up) = (label(), label());
    let row = gtk::Box::builder()
        .css_classes(["ii-netspeed"])
        .spacing(3)
        .width_request(180)
        .halign(gtk::Align::Center)
        .build();
    row.append(&icon("south", "ii-net-icon"));
    row.append(&down);
    row.append(&icon("north", "ii-net-icon"));
    row.append(&up);
    let last = Cell::new(stats::net_bytes());
    let weak = row.downgrade();
    glib::timeout_add_local(Duration::from_secs(1), move || {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        let now = stats::net_bytes();
        let then = last.replace(now);
        let d = speed(now.0.saturating_sub(then.0) as f64);
        let u = speed(now.1.saturating_sub(then.1) as f64);
        if down.label() != d {
            down.set_label(&d);
        }
        if up.label() != u {
            up.set_label(&u);
        }
        glib::ControlFlow::Continue
    });
    row.upcast()
}

/// WeatherBar's WMO code → Material Symbols name.
fn weather_icon(code: u8) -> &'static str {
    match code {
        0 | 1 => "clear_day",
        2 => "partly_cloudy_day",
        3 => "cloud",
        45 | 48 => "foggy",
        51..=67 | 80..=82 => "rainy",
        75 | 86 => "snowing_heavy",
        71..=77 | 85 => "snowing",
        95..=99 => "thunderstorm",
        _ => "cloud",
    }
}

fn weather(shell: &Shell) -> gtk::Widget {
    let glyph = icon("cloud", "ii-weather-icon");
    let temp = gtk::Label::builder().css_classes(["ii-weather-text"]).build();
    let row = gtk::Box::builder().css_classes(["ii-weather"]).spacing(4).build();
    // With the cat about, an ASCII sprite stands in for the icon.
    let code = Rc::new(Cell::new(None));
    let sprite = toys::weather_sprite(code.clone());
    row.append(&glyph);
    row.append(&sprite);
    row.append(&temp);
    let g = glyph.clone();
    toys::follow_style(shell, &row, move |on| {
        g.set_visible(!on);
        sprite.set_visible(on);
    });
    let group = group(&[row.upcast_ref()], None);
    group.set_visible(false);
    let Some(weather) = shell.get::<Weather>() else { return group.upcast() };

    util::set_pointer(&group);
    shell.anchor_panel("weather", &group);
    let click = gtk::GestureClick::builder().button(0).build();
    let (w, s) = (weather.clone(), shell.clone());
    click.connect_pressed(move |g, _, _, _| match g.current_button() {
        gdk::BUTTON_PRIMARY => {
            let _ = s.toggle_panel("weather");
        }
        gdk::BUTTON_SECONDARY => w.refresh_if_older(Duration::ZERO),
        _ => {}
    });
    group.add_controller(click);

    let weak = group.downgrade();
    let w = weather.clone();
    let update = move || {
        let Some(group) = weak.upgrade() else { return glib::ControlFlow::Break };
        let forecast = w.forecast();
        group.set_visible(forecast.is_some());
        if let Some(f) = forecast {
            glyph.set_label(weather_icon(f.code));
            code.set(Some((f.code, f.is_day)));
            temp.set_label(&format!("{:.0}°C", f.temp));
            group.set_tooltip_text(Some(crate::features::weather::describe(f.code, f.is_day)));
        }
        glib::ControlFlow::Continue
    };
    update();
    weather.connect_changed(update);
    group.upcast()
}

// ---- right area ------------------------------------------------------------

fn right_area(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let tray = crate::features::tray::tray(shell, monitor);
    tray.add_css_class("ii-tray");
    let indicators = indicators(shell);
    let row = gtk::Box::builder().spacing(5).halign(gtk::Align::End).hexpand(true).build();
    // ii's DynamicIsland sits before the tray; presses on it are not the area's.
    let rec = crate::features::quick::recording(shell, monitor);
    let island = afk::island();
    row.append(&rec);
    row.append(&island);
    row.append(&tray);
    row.append(&toys::bird(shell));
    row.append(&indicators);
    let hint = scroll_hint("volume_up", "Scroll to change volume", gtk::Align::End);
    let area = gtk::Overlay::builder().css_classes(["ii-right-area"]).child(&row).hexpand(true).build();
    area.add_overlay(&hint);

    let i = indicators.clone();
    on_hover(&area, move |on| {
        hint.set_reveal_child(on);
        set_class(&i, "hovered", on);
    });
    let i = indicators.downgrade();
    watch_panel(shell, &indicators, "sidebar_right", move |open| {
        if let Some(i) = i.upgrade() {
            set_class(&i, "toggled", open);
        }
    });
    let s = shell.clone();
    on_area_press(&area, Some(tray), move || {
        let _ = s.toggle_panel("sidebar_right");
    });
    let s = shell.clone();
    super::workspaces::on_scroll_steps(&area, move |step| {
        crate::features::audio::wheel(&s, -step);
    });
    area.upcast()
}

fn indicators(shell: &Shell) -> gtk::Box {
    let row = gtk::Box::builder().spacing(15).build();
    let button = gtk::Box::builder().css_classes(["ii-indicators"]).valign(gtk::Align::Center).build();
    button.append(&row);

    // A muted mic shows on the clock group's mic button, not here.
    let speaker = icon("volume_off", "ii-indicator");
    speaker.set_visible(false);
    row.append(&speaker);
    if let Some(audio) = shell.get::<Audio>() {
        let weak = row.downgrade();
        let update = move |state: &crate::features::audio::pulse::AudioState| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            speaker.set_visible(state.sink().is_some_and(|s| s.mute));
            glib::ControlFlow::Continue
        };
        update(&audio.state());
        audio.connect_changed(update);
    }

    let layout = gtk::Label::builder().css_classes(["ii-indicator", "ii-layout"]).visible(false).build();
    row.append(&layout);
    {
        let (s, weak) = (shell.clone(), layout.downgrade());
        let update = move || {
            let Some(layout) = weak.upgrade() else { return false };
            let name = super::workspaces::switchable_layout(&s.niri().state());
            if let Some(name) = &name {
                layout.set_label(&super::workspaces::layout_code(name).to_lowercase());
            }
            layout.set_visible(name.is_some());
            true
        };
        update();
        shell.niri().subscribe(move |changed| {
            if !changed.keyboard {
                return glib::ControlFlow::Continue;
            }
            if update() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    row.append(&notifications_indicator(shell));
    row.append(&network_indicator(shell));
    row.append(&bluetooth_indicator(shell));
    button
}

fn notifications_indicator(shell: &Shell) -> gtk::Widget {
    let glyph = icon("notifications", "ii-indicator");
    glyph.add_css_class("ii-ind-notif");
    let badge = gtk::Label::builder()
        .css_classes(["ii-badge"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .visible(false)
        .build();
    let overlay = gtk::Overlay::builder().child(&glyph).build();
    overlay.add_overlay(&badge);
    let Some(service) = shell.get::<Notifications>() else { return overlay.upcast() };
    let update = Rc::new({
        let (s, weak) = (shell.clone(), overlay.downgrade());
        let service = Rc::downgrade(&service);
        move || {
            let (Some(overlay), Some(service)) = (weak.upgrade(), service.upgrade()) else { return false };
            let dnd = s.dnd();
            let unread = service.unread();
            glyph.set_label(if dnd { "notifications_paused" } else { "notifications" });
            badge.set_label(&unread.to_string());
            badge.set_visible(!dnd && unread > 0);
            overlay.set_visible(dnd || unread > 0);
            true
        }
    });
    update();
    let u = update.clone();
    service.subscribe(move |e| {
        if matches!(e, Event::Icon(_)) {
            return glib::ControlFlow::Continue;
        }
        if u() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
    shell.connect_dnd(move |_| if update() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break });
    overlay.upcast()
}

fn network_indicator(shell: &Shell) -> gtk::Widget {
    let glyph = icon("signal_wifi_bad", "ii-indicator");
    glyph.add_css_class("ii-ind-net");
    let Some(network) = shell.get::<Network>() else {
        glyph.set_visible(false);
        return glyph.upcast();
    };
    let weak = glyph.downgrade();
    let update = move |state: &crate::features::network::NetState| {
        let Some(glyph) = weak.upgrade() else { return glib::ControlFlow::Break };
        let link = state.primary.as_ref().map(|p| &p.link);
        let name = match (state.status(), link) {
            (NetStatus::Connecting, _) => "signal_wifi_statusbar_not_connected",
            (NetStatus::Offline, _) => "wifi_find",
            (_, Some(Link::Wired { .. })) => "lan",
            (_, Some(Link::Wifi { strength, .. })) => match strength {
                84.. => "signal_wifi_4_bar",
                68..=83 => "network_wifi",
                51..=67 => "network_wifi_3_bar",
                34..=50 => "network_wifi_2_bar",
                18..=33 => "network_wifi_1_bar",
                _ => "signal_wifi_0_bar",
            },
            _ => "signal_wifi_bad",
        };
        glyph.set_label(name);
        glib::ControlFlow::Continue
    };
    update(&network.state());
    network.subscribe(update);
    glyph.upcast()
}

fn bluetooth_indicator(shell: &Shell) -> gtk::Widget {
    let glyph = icon("bluetooth", "ii-indicator");
    glyph.add_css_class("ii-ind-bt");
    glyph.set_visible(false);
    let Some(bt) = shell.get::<Bluetooth>() else { return glyph.upcast() };
    let weak = glyph.downgrade();
    let update = move |state: &crate::features::bluetooth::State| {
        let Some(glyph) = weak.upgrade() else { return glib::ControlFlow::Break };
        glyph.set_visible(state.available);
        let name = if state.powered { "bluetooth" } else { "bluetooth_disabled" };
        if glyph.label() != name {
            glyph.set_label(name);
        }
        glib::ControlFlow::Continue
    };
    update(&bt.state());
    bt.subscribe(update);
    glyph.upcast()
}
