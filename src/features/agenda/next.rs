//! The bar's "next up": the next event within three hours or the next timed task
//! due today, with a relative time.

use std::rc::Rc;

use chrono::{DateTime, Local};
use gtk::{glib, pango, prelude::*};

use super::clock::Ticker;
use super::data::Agenda;
use super::dates;
use super::widgets::set_class;
use crate::app::Shell;
use crate::util;

pub fn module(shell: &Shell, agenda: &Rc<Agenda>, ticker: &Ticker) -> gtk::Widget {
    let glyph = gtk::Label::builder().css_classes(["next-glyph"]).build();
    let title = gtk::Label::builder()
        .css_classes(["next-title"])
        .single_line_mode(true)
        .ellipsize(pango::EllipsizeMode::End)
        .max_width_chars(24)
        .build();
    let when = gtk::Label::builder().css_classes(["next-when"]).build();
    let row = gtk::Box::builder().css_classes(["next-row"]).build();
    row.append(&glyph);
    row.append(&title);
    row.append(&when);
    let button = gtk::Button::builder()
        .css_classes(["module", "next_up"])
        .child(&row)
        .visible(false)
        .build();
    let shell = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = shell.toggle_panel("agenda") {
            log::warn!("next_up: {e}");
        }
    });

    let render = Rc::new(glib::clone!(
        #[weak]
        button,
        #[weak]
        glyph,
        #[weak]
        title,
        #[weak]
        when,
        #[weak]
        agenda,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |now: DateTime<Local>| {
            let Some(next) = agenda.next_up(now) else {
                button.set_visible(false);
                return glib::ControlFlow::Continue;
            };
            let (label, urgent) = dates::until_label(now, next.at);
            glyph.set_label(next.glyph);
            title.set_label(&next.title);
            when.set_label(&label);
            set_class(&button, "urgent", urgent);
            set_class(&button, "stale", next.stale);
            button.set_tooltip_text(Some(&format!("{} · {}", next.title, dates::clock(next.at))));
            button.set_visible(true);
            glib::ControlFlow::Continue
        }
    ));
    render(Local::now());
    let tick = render.clone();
    ticker.connect(move |now| tick(*now));
    agenda.connect_changed(move || render(Local::now()));
    button.upcast()
}
