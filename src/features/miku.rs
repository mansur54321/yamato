//! Miku's split top bar and desktop. The two music views share the shell's
//! MPRIS connection. Only a mapped, playing track needs a position timer.

mod face;
mod status;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use chrono::{Datelike, Local, Timelike};
use gtk::{gdk, gio, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

use super::agenda::{Ticker, dates::{MONTH, WEEK}};
use super::media::{
    fmt_time,
    mpris::{Media, Status},
    seek::SeekBar,
};
use super::rail::{
    self,
    desktop::{player, weather},
    secondary,
};
use super::{power, quick, tray, workspaces};
use crate::app::Shell;
use crate::{style, util};

fn open(shell: &Shell, name: &str) {
    if let Err(error) = shell.toggle_panel(name) {
        log::warn!("miku: {error}");
    }
}

fn action(shell: &Shell, name: &'static str, hint: &str, body: &impl IsA<gtk::Widget>) -> gtk::Button {
    let b = gtk::Button::builder().child(body).tooltip_text(hint).css_classes(["mi-action"]).build();
    shell.anchor_panel(name, &b);
    let s = shell.clone();
    util::on_press(&b, move || {
        if name == "overview" {
            let _ = s.run_command(&["overview".into(), "toggle".into()]);
        } else {
            open(&s, name);
        }
    });
    b.update_property(&[gtk::accessible::Property::Label(hint)]);
    util::set_pointer(&b);
    b
}

pub(crate) fn groups(shell: &Shell, monitor: &gdk::Monitor) -> gtk::CenterBox {
    let cfg: super::BarConfig = crate::config::section("bar");
    let show = |name: &str| !cfg.hide.iter().any(|s| s == name);
    let width = monitor.geometry().width();
    let group = |class| gtk::Box::builder().hexpand(false).css_classes(["mi-group", class]).build();
    let left = group("mi-left");
    let center = group("mi-center");
    let right = group("mi-right");
    let logo = gtk::Box::builder().css_classes(["mi-mark"]).build();
    let apps = action(shell, "overview", "Приложения  ·  Super+D\nПравая кнопка — темы", &logo);
    apps.add_css_class("mi-apps");
    let s = shell.clone();
    secondary(&apps, move || open(&s, "styles"));
    left.append(&apps);
    if width >= 1120 && show("day") {
        left.append(&super::day::button(shell));
    }
    if width >= 1120 && show("title") {
        let slots = match width { 0..1280 => 1, 1280..1560 => 2, 1560..1880 => 3, _ => 4 };
        left.append(&applications(shell, monitor, slots));
    }
    if show("media") {
        left.append(&gtk::Box::builder().css_classes(["mi-divider"]).build());
        left.append(&now_playing(shell, width));
    }
    if show("resources") {
        left.append(&gtk::Box::builder().css_classes(["mi-divider"]).build());
        left.append(&status::resources(shell, width));
    }
    if show("workspaces") {
        center.append(&rail::workspace_strip(shell, monitor, true));
        shell.anchor_panel("desktops", &center);
    } else {
        center.set_visible(false);
    }
    if show("recording") {
        right.append(&quick::recording(shell, monitor));
    }
    if show("updates") {
        right.append(&super::ii_bar::afk::island(shell, monitor));
    }
    if show("network") {
        right.append(&status::network(shell, width));
    }
    if width >= 1120 && show("network") {
        right.append(&gtk::Box::builder().css_classes(["mi-divider"]).build());
    }
    if show("tray") && width >= 1280 {
        let slots = if width < 1440 { 2 } else if width < 1700 { 3 } else if width < 2050 { 4 } else { 6 };
        right.append(&tray::compact(shell, monitor, slots));
    }
    if show("keyboard") && width >= 1050 {
        let kb = workspaces::keyboard(shell, monitor);
        util::set_pointer(&kb);
        right.append(&kb);
    }
    if show("vpn") && width >= 1000 {
        right.append(&status::vpn(shell));
    }
    if show("volume") {
        right.append(&rail::sound_button(shell));
    }
    if show("battery") {
        right.append(&power::battery_module(shell, true));
    }
    if show("notifications") {
        right.append(&rail::bell(shell));
    }
    if show("clock") {
        if width >= 1120 {
            right.append(&gtk::Box::builder().css_classes(["mi-divider"]).build());
        }
        let time = gtk::Label::builder().css_classes(["mi-clock"]).build();
        let weak = time.downgrade();
        let tick = move |now: &chrono::DateTime<Local>| {
            let Some(time) = weak.upgrade() else { return glib::ControlFlow::Break };
            time.set_label(&now.format("%H:%M").to_string());
            glib::ControlFlow::Continue
        };
        tick(&Local::now());
        if let Some(ticker) = shell.get::<Ticker>() {
            ticker.connect(tick);
        }
        right.append(&action(shell, "agenda", "Календарь и события", &time));
    }
    let control = action(shell, "instruments", "Управление  ·  правая кнопка — сеанс", &util::icon("tune"));
    // Resolve the panel's fonts and preferred width once while the pointer
    // approaches the button. The panel stays unmapped until it is pressed.
    let prepare = gtk::EventControllerMotion::new();
    let s = shell.clone();
    let ready = Cell::new(false);
    prepare.connect_enter(move |_, _, _| {
        if !ready.replace(true) && let Ok(panel) = s.panel("instruments") {
            panel.window().measure(gtk::Orientation::Horizontal, -1);
        }
    });
    control.add_controller(prepare);
    let s = shell.clone();
    secondary(&control, move || open(&s, "session"));
    control.add_css_class("mi-control");
    right.append(&control);

    let bar = gtk::CenterBox::builder()
        .hexpand(true)
        .css_classes(["mi-top"])
        .start_widget(&left)
        .center_widget(&center)
        .end_widget(&right)
        .build();
    if width < 1700 {
        bar.add_css_class("compact");
    }
    if width < 1880 {
        bar.add_css_class("narrow");
    }
    if width < 1120 {
        bar.add_css_class("small");
    }
    if width < 900 {
        bar.add_css_class("tiny");
    }
    bar
}

fn applications(shell: &Shell, monitor: &gdk::Monitor, limit: usize) -> gtk::Box {
    let row = gtk::Box::builder().visible(false).css_classes(["mi-app-list"]).build();
    let output = monitor.connector().unwrap_or_default();
    let mut slots = Vec::with_capacity(limit);
    for _ in 0..limit {
        let id = Rc::new(std::cell::Cell::new(0));
        let image = gtk::Image::builder().pixel_size(18).build();
        let button = gtk::Button::builder().child(&image).css_classes(["mi-app"]).build();
        util::set_pointer(&button);
        let (s, selected) = (shell.clone(), id.clone());
        button.connect_clicked(move |_| s.niri().action(niri_ipc::Action::FocusWindow { id: selected.get() }));
        row.append(&button);
        slots.push((button, image, id));
    }
    let weak = row.downgrade();
    let s = shell.clone();
    shell.niri().subscribe(move |changed| {
        let Some(row) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !changed.workspaces && !changed.windows {
            return glib::ControlFlow::Continue;
        }
        let state = s.niri().state();
        let active =
            state.workspaces.workspaces.values().find(|w| w.is_active && w.output.as_deref() == Some(output.as_str()));
        let mut visible: Vec<_> =
            state.windows.windows.values().filter(|w| active.is_some_and(|a| w.workspace_id == Some(a.id))).collect();
        visible.sort_unstable_by_key(|w| w.id);
        if let Some(i) = visible.iter().position(|w| w.is_focused)
            && i >= limit
        {
            visible.swap(limit - 1, i);
        }
        row.set_visible(!visible.is_empty());
        for (i, (button, image, id)) in slots.iter().enumerate() {
            button.set_visible(i < visible.len());
            let Some(w) = visible.get(i) else { continue };
            if id.replace(w.id) != w.id {
                image.set_from_gicon(&super::ii_bar::app_icon(
                    w.app_id.as_deref().unwrap_or("application-x-executable"),
                ));
            }
            let tip = w.title.as_deref().or(w.app_id.as_deref());
            if button.tooltip_text().as_deref() != tip {
                button.set_tooltip_text(tip);
            }
            power::set_class(button, "front", w.is_focused);
            power::set_class(button, "urgent", w.is_urgent);
        }
        glib::ControlFlow::Continue
    });
    row
}

fn now_playing(shell: &Shell, width: i32) -> gtk::Box {
    let row = gtk::Box::builder().css_classes(["mi-song"]).build();
    let info = gtk::Box::builder().spacing(8).build();
    let glyph = util::icon("headphones");
    let signal = gtk::Stack::builder().hexpand(false).transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(160).valign(gtk::Align::Center).build();
    signal.add_named(&glyph, Some("idle"));
    let animated = super::media::equalizer(&signal);
    let title = gtk::Label::builder()
        .label("Музыка")
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .max_width_chars(super::media::title_width().min(match width {
            0..1280 => 6, 1280..1440 => 8, 1440..1560 => 12, 1560..1880 => 16, 1880..2050 => 23, _ => 29,
        }))
        .visible(width >= 1120)
        .css_classes(["mi-title"])
        .build();
    info.append(&signal);
    info.append(&title);
    let song = action(shell, "media", "Плеер  ·  Super+M", &info);
    row.append(&song);
    let Some(media) = shell.get::<Media>() else { return row };
    let m = media.clone();
    secondary(&song, move || m.play_pause());
    let m = media.clone();
    workspaces::on_scroll_steps(&song, move |step| if step < 0 { m.previous() } else { m.next() });
    let play = util::icon("play_arrow");
    play.add_css_class("fill");
    let button = gtk::Button::builder().css_classes(["mi-small-play"]).child(&play).build();
    util::set_pointer(&button);
    let m = media.clone();
    button.connect_clicked(move |_| m.play_pause());
    row.append(&button);
    let weak = row.downgrade();
    let render = move |media: &Media| {
        let Some(_row) = weak.upgrade() else { return glib::ControlFlow::Break };
        let player = media.active().filter(|p| !p.title.is_empty());
        button.set_visible(player.is_some() && width >= 1000);
        if let Some(p) = player {
            let playing = p.status == Status::Playing;
            signal.set_visible_child_name(if playing && animated { "sound" } else { "idle" });
            glyph.set_label(if playing && !animated { "graphic_eq" } else { "headphones" });
            play.set_label(if playing { "pause" } else { "play_arrow" });
            button.set_sensitive(if playing { p.can_pause } else { p.can_play });
            button.set_tooltip_text(Some(if playing { "Пауза" } else { "Воспроизвести" }));
            title.set_label(&p.title);
            song.set_tooltip_text(Some(&format!(
                "{}\n{}",
                p.title,
                if p.artist.is_empty() { p.name() } else { &p.artist }
            )));
        } else {
            signal.set_visible_child_name("idle");
            glyph.set_label("headphones");
            title.set_label("Музыка");
            song.set_tooltip_text(Some("Плеер  ·  Super+M"));
        }
        glib::ControlFlow::Continue
    };
    render(&media);
    media.connect_changed(render);
    row
}

pub fn desktop(shell: &Shell, layout: style::Layout) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["mi-desk"]).build();
    if layout == style::Layout::Split {
        root.add_css_class("mi-split");
    }
    let header = gtk::Box::builder().css_classes(["mi-date-row"]).build();
    let index = gtk::Label::builder().css_classes(["mi-zero-one"]).build();
    let date = gtk::Label::builder().css_classes(["mi-date"]).build();
    let sky = weather(shell, true);
    util::set_pointer(&sky);
    let s = shell.clone();
    util::on_press(&sky, move || open(&s, "weather"));
    header.append(&index);
    if layout == style::Layout::Split {
        let s = shell.clone();
        util::set_pointer(&index);
        util::on_press(&index, move || open(&s, "agenda"));
    }
    util::set_pointer(&date);
    date.add_css_class("glass-target");
    date.set_tooltip_text(Some("Календарь"));
    let s = shell.clone();
    util::on_press(&date, move || open(&s, "agenda"));
    header.append(&date);
    header.append(&gtk::Box::builder().css_classes(["mi-rule"]).hexpand(true).valign(gtk::Align::Center).build());
    header.append(&sky);
    root.append(&header);

    let clock = face::Face::new();
    root.append(&clock);
    let s = shell.clone();
    util::set_pointer(&clock);
    util::on_press(&clock, move || open(&s, "agenda"));
    let weak = root.downgrade();
    let tick = move |now: &chrono::DateTime<Local>| {
        let Some(_root) = weak.upgrade() else { return glib::ControlFlow::Break };
        if layout == style::Layout::Split {
            index.set_label(&format!("{:02}", now.day()));
            date.set_label(&format!("{} · {}", MONTH[now.month0() as usize], WEEK[now.weekday().num_days_from_monday() as usize]));
        } else {
            index.set_label(util::kanji_weekday(now.weekday()));
            date.set_label(&format!(
                "{}, {} {}",
                WEEK[now.weekday().num_days_from_monday() as usize],
                now.day(),
                MONTH[now.month0() as usize]
            ));
        }
        clock.set_time(now.hour(), now.minute());
        glib::ControlFlow::Continue
    };
    tick(&Local::now());
    if let Some(ticker) = shell.get::<Ticker>() {
        ticker.connect(tick);
    }

    let player_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["mi-player"]).build();
    let transport = player(shell, false);
    player_box.append(&transport);
    if let Some(media) = shell.get::<Media>() {
        player_box.append(&timeline(shell, media, super::media::show_spectrum()));
    }
    let reveal = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(240)
        .child(&player_box)
        .build();
    transport.bind_property("visible", &reveal, "reveal-child").sync_create().build();
    root.append(&reveal);
    root
}

#[derive(Clone, Copy, PartialEq)]
enum Print { Frequency, Porcelain, Sound, Stars, Other }

fn print(path: &Path) -> Print {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("Частота - 204407.png") => Print::Frequency,
        Some("Белый шум - 302716.jpg") => Print::Porcelain,
        Some("Первый звук - 209351.png") => Print::Sound,
        Some("Созвездие - 289198.jpg") => Print::Stars,
        _ => Print::Other,
    }
}

pub(crate) fn palette(meta: &style::Meta) -> &'static str {
    if !meta.split { return ""; }
    match meta.chosen.as_deref().or(meta.wallpaper.as_deref()).map(print) {
        Some(Print::Frequency) => "--voice: #92f3cf; --echo: #ffda62; --night: #101d1c;",
        Some(Print::Porcelain) => "--voice: #b8cbff; --echo: #ffaacb; --night: #171935;",
        Some(Print::Sound) => "--voice: #6eeaff; --echo: #ff80c2; --night: #081530;",
        Some(Print::Stars) => "--voice: #84effa; --echo: #ffadcb; --night: #0f172d;",
        _ => "",
    }
}

pub(super) fn position(geo: gdk::Rectangle, image: &Path) -> Option<(i32, i32)> {
    let (w, h) = (geo.width(), geo.height());
    let (x, y) = match print(image) {
        Print::Frequency => (6, 11),
        Print::Porcelain => (8, 27),
        Print::Sound => (10, 13),
        Print::Stars => (14, 29),
        Print::Other => return None,
    };
    Some(((w * x / 100).clamp(15, 680), (h * y / 100).clamp(66, (h - 407).max(66))))
}

pub(super) fn contrast(desk: &gtk::Box, geo: gdk::Rectangle, path: PathBuf, generation: Rc<Cell<u64>>) {
    let current = generation.get().wrapping_add(1);
    generation.set(current);
    let weak = desk.downgrade();
    let screen = (geo.width(), geo.height());
    let split = desk.has_css_class("mi-split");
    let art = if split { print(&path) } else { Print::Other };
    power::set_class(desk, "porcelain", art == Print::Porcelain);
    power::set_class(desk, "frequency", art == Print::Frequency);
    let fixed = split.then(|| position(geo, &path)).flatten();
    let (left, top) = fixed.unwrap_or((rail::margin(screen.0, style::Layout::Bar), screen.1 / 2 - 134));
    if art == Print::Porcelain || art == Print::Stars || (art == Print::Frequency && screen.0 >= 1560 && screen.1 >= 910) {
        desk.remove_css_class("sunlit");
        return;
    }
    let area = (
        left + 14,
        top,
        if screen.0 < 1700 { 316 } else { 408 },
        218,
    );
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(45)).await;
        if generation.get() != current || weak.upgrade().is_none() {
            return;
        }
        let bright = gio::spawn_blocking(move || {
            super::wallpaper::thumbs::preview(&path, true).is_some_and(|img| img.bright_region(screen, area))
        })
        .await
        .unwrap_or(false);
        if let Some(desk) = weak.upgrade()
            && generation.get() == current
        {
            power::set_class(&desk, "sunlit", bright);
        }
    });
}

/// Listen to wallpaper changes without polling while idle.
pub(super) fn watch_background(desk: &gtk::Box, monitor: &gdk::Monitor, window: &gtk::Window) {
    let output = monitor.connector();
    let generation = Rc::new(Cell::new(0));
    let weak = desk.downgrade();
    let screen = monitor.downgrade();
    let window = window.downgrade();
    let refresh = move || {
        let (Some(desk), Some(screen)) = (weak.upgrade(), screen.upgrade()) else { return };
        if let Some(path) = style::displayed_image(output.as_deref()) {
            if desk.has_css_class("mi-split") && let Some(window) = window.upgrade() {
                let geo = screen.geometry();
                let pos = position(geo, &path);
                window.set_anchor(Edge::Top, pos.is_some());
                window.set_margin(Edge::Top, pos.map_or(0, |(_, y)| y));
                window.set_margin(Edge::Left, pos.map_or_else(|| rail::margin(geo.width(), style::Layout::Split), |(x, _)| x));
            }
            contrast(&desk, screen.geometry(), path, generation.clone());
        }
    };
    refresh();
    let refresh_size = refresh.clone();
    let signal = RefCell::new(Some(monitor.connect_geometry_notify(move |_| refresh_size())));
    let screen = monitor.clone();
    desk.connect_destroy(move |_| {
        if let Some(id) = signal.take() {
            screen.disconnect(id);
        }
    });
    let m = monitor.clone();
    let watcher = Rc::new(RefCell::new(None));
    let slot = watcher.clone();
    desk.connect_map(move |_| {
        refresh();
        let Some((record, _)) = style::wallpaper_entry(m.connector().as_deref()) else { return };
        let Ok(file) =
            gio::File::for_path(record).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        else {
            return;
        };
        let update = refresh.clone();
        file.connect_changed(move |_, _, _, _| update());
        slot.replace(Some(file));
    });
    desk.connect_unmap(move |_| {
        watcher.take();
    });
}

pub(super) fn timeline(shell: &Shell, media: Rc<Media>, spectrum: bool) -> gtk::Box {
    let row = gtk::Box::builder().css_classes(["mi-timeline"]).build();
    let elapsed = gtk::Label::new(None);
    let total = gtk::Label::new(None);
    let seek = SeekBar::new();
    seek.set_hexpand(true);
    seek.add_css_class("mi-seek");
    row.append(&elapsed);
    let wave = super::media::add_spectrum(shell, &row, &media, Some(&seek), spectrum);
    row.append(&total);
    let m = media.clone();
    seek.connect_seek(move |fraction| {
        if let Some(p) = m.active().filter(|p| p.can_seek && p.length_us > 0) {
            m.set_position((p.length_us as f64 * fraction).round() as i64);
        }
    });
    let (m, label) = (media.clone(), elapsed.downgrade());
    let dragging = Rc::new(Cell::new(false));
    let preview = dragging.clone();
    seek.connect_preview(move |fraction| {
        preview.set(fraction.is_some());
        if let Some(label) = label.upgrade() && let Some(p) = m.active() {
            let pos = fraction.map_or_else(|| p.position(), |f| (p.length_us as f64 * f) as i64);
            label.set_label(&fmt_time(pos));
        }
    });
    let weak = row.downgrade();
    let timer = Rc::new(RefCell::new(None::<glib::SourceId>));
    let clock = timer.clone();
    let render = move |media: &Media| {
        let Some(row) = weak.upgrade() else { return glib::ControlFlow::Break };
        if let Some(id) = clock.take() {
            id.remove();
        }
        let player = media.active().filter(|p| p.length_us > 0 && p.position_known());
        row.set_visible(wave || player.is_some());
        elapsed.set_visible(player.is_some());
        total.set_visible(player.is_some());
        seek.set_visible(player.is_some());
        // Showing a previously hidden row can synchronously fire the map handler.
        if clock.borrow().is_some() {
            return glib::ControlFlow::Continue;
        }
        let Some(p) = player else { return glib::ControlFlow::Continue };
        seek.set_sensitive(p.can_seek);
        total.set_label(&fmt_time(p.length_us));
        let playing = p.status == Status::Playing;
        let dragging = dragging.clone();
        let update = move |seek: &SeekBar, elapsed: &gtk::Label| {
            let pos = p.position();
            if !dragging.get() { elapsed.set_label(&fmt_time(pos)); }
            seek.set_fraction(pos as f64 / p.length_us as f64);
            pos < p.length_us
        };
        if update(&seek, &elapsed) && playing && row.is_mapped() {
            let (seek, elapsed, timer) = (seek.downgrade(), elapsed.downgrade(), clock.clone());
            let id = glib::timeout_add_local(Duration::from_millis(500), move || {
                if let (Some(bar), Some(label)) = (seek.upgrade(), elapsed.upgrade())
                    && bar.is_mapped()
                    && update(&bar, &label)
                {
                    return glib::ControlFlow::Continue;
                }
                timer.take();
                glib::ControlFlow::Break
            });
            clock.replace(Some(id));
        }
        glib::ControlFlow::Continue
    };
    let m = media.clone();
    let refresh = render.clone();
    row.connect_map(move |_| {
        refresh(&m);
    });
    row.connect_unmap(move |_| {
        if let Some(id) = timer.take() {
            id.remove();
        }
    });
    render(&media);
    media.connect_changed(render);
    row
}
