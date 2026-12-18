//! One small layer on the empty desktop. No full-screen texture, no
//! per-second polling, and no input outside the clock and player.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Datelike, Local, Timelike};
use gtk::{gdk, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::super::{
    agenda::Ticker,
    media::{
        art,
        mpris::{Media, Status},
    },
    weather::Weather,
};
use super::{column, toggle};
use crate::app::Shell;
use crate::style::Layout;
use crate::util;

use super::super::agenda::dates::{MONTH, WEEK};
pub fn desktop_content(shell: &Shell, layout: Layout) -> gtk::Box {
    if layout != Layout::Rail {
        return super::super::miku::desktop(shell, layout);
    }
    let root = column("horizon");
    let stamp = gtk::Label::builder().css_classes(["date-stamp"]).build();
    let date = gtk::Label::builder().css_classes(["horizon-date"]).xalign(0.0).build();
    let line = gtk::Box::builder().css_classes(["horizon-line"]).hexpand(true).valign(gtk::Align::Center).build();
    let header = gtk::Box::builder().spacing(12).build();
    header.append(&stamp);
    header.append(&date);
    header.append(&line);
    let sky = weather(shell, true);
    util::set_pointer(&sky);
    let s = shell.clone();
    util::on_press(&sky, move || toggle(&s, "weather"));
    header.append(&sky);
    root.append(&header);

    let hour = gtk::Label::builder().css_classes(["desk-digits"]).build();
    let minute =
        gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideUp).transition_duration(290).build();
    for slot in ["first", "second"] {
        let digits = gtk::Label::builder().css_classes(["desk-digits", "minutes"]).build();
        minute.add_named(&digits, Some(slot));
    }
    let clock = gtk::Box::builder().css_classes(["horizon-time"]).halign(gtk::Align::Center).build();
    clock.append(&hour);
    let colon = column("colon");
    colon.set_valign(gtk::Align::Center);
    for _ in 0..2 {
        colon.append(&gtk::Box::builder().css_classes(["colon-stop"]).build());
    }
    clock.append(&colon);
    clock.append(&minute);
    util::set_pointer(&clock);
    let s = shell.clone();
    util::on_press(&clock, move || toggle(&s, "agenda"));
    root.append(&clock);

    let tick = glib::clone!(
        #[weak]
        stamp,
        #[weak]
        date,
        #[weak]
        hour,
        #[weak]
        minute,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |now: &chrono::DateTime<Local>| {
            stamp.set_label(util::kanji_weekday(now.weekday()));
            date.set_label(&format!(
                "{}, {} {}",
                WEEK[now.weekday().num_days_from_monday() as usize],
                now.day(),
                MONTH[now.month0() as usize]
            ));
            hour.set_label(&format!("{:02}", now.hour()));
            let slot = if minute.visible_child_name().as_deref() == Some("first") { "second" } else { "first" };
            if let Some(digits) = minute.child_by_name(slot).and_downcast::<gtk::Label>() {
                digits.set_label(&format!("{:02}", now.minute()));
                minute.set_visible_child_name(slot);
            }
            glib::ControlFlow::Continue
        }
    );
    tick(&Local::now());
    if let Some(ticker) = shell.get::<Ticker>() {
        ticker.connect(tick);
    }

    let transport = player(shell, false);
    let box_ = column("ak-album");
    box_.append(&transport);
    if let Some(media) = shell.get::<Media>() {
        super::super::media::add_spectrum(shell, &box_, &media, None, super::super::media::show_spectrum());
    }
    transport.bind_property("visible", &box_, "visible").sync_create().build();
    root.append(&box_);
    root
}

pub fn margin(width: i32, layout: Layout) -> i32 {
    if layout != Layout::Rail {
        (width * 23 / 100 - 202).clamp(44, 550)
    } else {
        (width / 5 - 138).clamp(99, 440)
    }
}

pub fn desktop(shell: &Shell, monitor: &gdk::Monitor, layout: Layout) -> gtk::Window {
    let root = desktop_content(shell, layout);
    let child = crate::widgets::RevealBin::new(crate::widgets::Reveal::Fade, &root);
    let window = gtk::Window::builder()
        .application(shell.app())
        .child(&child)
        .resizable(false)
        .css_classes(["yamato-desktop"])
        .build();
    window.init_layer_shell();
    window.set_namespace(Some("yamato-desktop"));
    window.set_layer(Layer::Bottom);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(monitor));
    window.set_anchor(Edge::Left, true);
    window.set_exclusive_zone(-1);
    let weak = window.downgrade();
    let size = move |m: &gdk::Monitor| {
        if let Some(window) = weak.upgrade() {
            let width = m.geometry().width();
            window.set_margin(Edge::Left, margin(width, layout));
            super::set_class(&window, "narrow", width < 1700);
        }
    };
    size(monitor);
    let signal = RefCell::new(Some(monitor.connect_geometry_notify(size)));
    let m = monitor.clone();
    window.connect_destroy(move |_| {
        if let Some(id) = signal.take() { m.disconnect(id); }
    });
    if layout != Layout::Rail {
        super::super::miku::watch_background(&root, monitor, &window);
    }
    window
}

pub(in crate::features) fn weather(shell: &Shell, large: bool) -> gtk::Box {
    let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).css_classes(["rail-weather"]).build();
    let icon = util::icon("cloud");
    let temp = gtk::Label::new(None);
    row.append(&icon);
    row.append(&temp);
    row.set_visible(false);
    let Some(weather) = shell.get::<Weather>() else { return row };
    let (weak, service) = (row.downgrade(), Rc::downgrade(&weather));
    let render = move || {
        let (Some(row), Some(service)) = (weak.upgrade(), service.upgrade()) else { return glib::ControlFlow::Break };
        if let Some(f) = service.forecast() {
            let name = match f.code {
                0 | 1 if f.is_day => "sunny",
                0 | 1 => "clear_night",
                45 | 48 => "foggy",
                51..=67 | 80..=82 => "rainy",
                71..=77 | 85..=86 => "weather_snowy",
                95..=99 => "thunderstorm",
                _ => "cloud",
            };
            icon.set_label(name);
            temp.set_label(&format!("{:.0}°{}", f.temp, if large { "C" } else { "" }));
            row.set_visible(true);
            super::set_class(&row, "stale", service.is_stale());
        }
        glib::ControlFlow::Continue
    };
    render();
    weather.connect_changed(render);
    row
}

pub(in crate::features) fn player(shell: &Shell, in_drawer: bool) -> gtk::Box {
    let row = gtk::Box::builder().css_classes(["turntable"]).spacing(8).visible(false).build();
    let Some(media) = shell.get::<Media>() else { return row };
    // A panorama or video frame should not resize the player or move the clock.
    let art = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(245).build();
    for slot in ["front", "back"] {
        art.add_named(&gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Cover).build(), Some(slot));
    }
    art.connect_transition_running_notify(|stack| {
        if !stack.is_transition_running() {
            let active = stack.visible_child_name();
            for name in ["front", "back"] {
                if active.as_deref() != Some(name)
                    && let Some(pic) = stack.child_by_name(name).and_downcast::<gtk::Picture>()
                {
                    pic.set_paintable(gdk::Paintable::NONE);
                }
            }
        }
    });
    let sleeve = gtk::Overlay::builder()
        .css_classes(["sleeve"])
        .valign(gtk::Align::Center)
        .overflow(gtk::Overflow::Hidden)
        .build();
    let vinyl = super::super::media::vinyl::Vinyl::new(&art);
    sleeve.add_overlay(&vinyl);
    let info = gtk::Stack::builder().css_classes(["liner"]).transition_type(gtk::StackTransitionType::SlideUp)
        .transition_duration(235).build();
    info.set_valign(gtk::Align::Center);
    info.set_hexpand(true);
    let label = |class| {
        gtk::Label::builder()
            .css_classes([class])
            .single_line_mode(true)
            .max_width_chars(if in_drawer { 18 } else { 1 })
            .ellipsize(pango::EllipsizeMode::End)
            .xalign(0.0)
            .build()
    };
    let captions = ["front", "back"].map(|name| {
        let lines = column("song-lines");
        let (title, artist) = (label("track"), label("artist"));
        lines.append(&title);
        lines.append(&artist);
        info.add_named(&lines, Some(name));
        (name, title, artist)
    });
    let album = gtk::Box::builder().spacing(12).hexpand(true).css_classes(["mi-album"]).build();
    album.append(&sleeve);
    album.append(&info);
    row.append(&album);
    util::set_pointer(&album);
    let s = shell.clone();
    let weak = album.downgrade();
    util::on_press(&album, move || {
        if !in_drawer && !s.is_panel_open("media")
            && let Some(card) = weak.upgrade().and_then(|album| album.parent()).and_then(|row| row.parent())
            && let Ok(panel) = s.panel("media")
        {
            panel.expand_from(&card);
        }
        toggle(&s, "media");
    });
    let mut controls = Vec::new();
    for (i, (glyph, hint)) in
        [("skip_previous", "Назад"), ("play_arrow", "Воспроизведение"), ("skip_next", "Вперёд")].into_iter().enumerate()
    {
        let icon = util::icon(glyph);
        icon.add_css_class("fill");
        let button = gtk::Button::builder()
            .child(&icon)
            .css_classes(["transport"])
            .tooltip_text(hint)
            .valign(gtk::Align::Center)
            .build();
        if i == 1 {
            button.add_css_class("play");
        }
        button.add_css_class(["desk-prev", "desk-play", "desk-next"][i]);
        util::set_pointer(&button);
        let m = media.clone();
        button.connect_clicked(move |_| match i {
            0 => m.previous(),
            1 => m.play_pause(),
            _ => m.next(),
        });
        row.append(&button);
        controls.push((button, icon));
    }
    let url = Rc::new(RefCell::new(String::new()));
    let weak = row.downgrade();
    let render = move |media: &Media| {
        let Some(row) = weak.upgrade() else { return glib::ControlFlow::Break };
        let Some(p) = media.active().filter(|p| !p.title.is_empty()) else {
            row.set_visible(false);
            url.borrow_mut().clear();
            vinyl.set_loaded(false);
            vinyl.set_playing(false);
            for name in ["front", "back"] {
                if let Some(pic) = art.child_by_name(name).and_downcast::<gtk::Picture>() {
                    pic.set_paintable(gdk::Paintable::NONE);
                }
            }
            return glib::ControlFlow::Continue;
        };
        row.set_visible(true);
        let artist = if p.artist.is_empty() { p.name() } else { &p.artist };
        let current = usize::from(info.visible_child_name().as_deref() == Some("back"));
        if captions[current].1.label() != p.title || captions[current].2.label() != artist {
            let (name, title, by) = &captions[1 - current];
            title.set_label(&p.title);
            by.set_label(artist);
            info.set_visible_child_name(name);
        }
        let playing = p.status == Status::Playing;
        vinyl.set_playing(playing);
        album.set_tooltip_text(Some(&format!("{}\n{}", p.title, artist)));
        controls[1].1.set_label(if playing { "pause" } else { "play_arrow" });
        controls[0].0.set_sensitive(p.can_prev);
        controls[1].0.set_sensitive(if playing { p.can_pause } else { p.can_play });
        controls[2].0.set_sensitive(p.can_next);
        if *url.borrow() != p.art_url {
            *url.borrow_mut() = p.art_url.clone();
            if p.art_url.is_empty() {
                vinyl.set_loaded(false);
            } else {
                let frame = vinyl.downgrade();
                let (target, current, expected) = (art.downgrade(), url.clone(), p.art_url.clone());
                art::load(&p.art_url, 116, move |result| {
                    if *current.borrow() == expected
                        && let Some(frame) = frame.upgrade()
                        && let Some(target) = target.upgrade()
                    {
                        let slot = if target.visible_child_name().as_deref() == Some("front") { "back" } else { "front" };
                        if let Some((cover, _)) = result
                            && let Some(pic) = target.child_by_name(slot).and_downcast::<gtk::Picture>() {
                            pic.set_paintable(Some(&cover));
                            target.set_visible_child_name(slot);
                            frame.set_loaded(true);
                        } else { frame.set_loaded(false); }
                    }
                });
            }
        }
        glib::ControlFlow::Continue
    };
    render(&media);
    media.connect_changed(render);
    row
}
