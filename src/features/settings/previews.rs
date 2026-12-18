use std::cell::RefCell;
use std::rc::Rc;

use gtk::{glib, prelude::*};

use super::{Input, column, label};
use crate::app::Shell;
use crate::features::{
    agenda::{Agenda, Status, rank},
    media::mpris::Media,
    miku, power, rail,
};
use crate::widgets::Meter;

/// Adjust the opacity on a sample of the pinned CPU widget, never on
/// the actual overlay until the settings are saved.
pub(super) fn widgets(shell: &Shell, opacity: &gtk::Adjustment, darken: &gtk::Switch) -> gtk::Overlay {
    let frame = gtk::Overlay::builder().overflow(gtk::Overflow::Hidden).css_classes(["pref-scene"]).build();
    let poster = super::image();
    let s = shell.clone();
    poster.connect_map(move |picture| {
        picture.set_paintable(gtk::gdk::Paintable::NONE);
        if let Some(path) = super::active_image(&s) {
            super::load_image(&s, picture, path, true);
        }
    });
    poster.connect_unmap(|picture| {
        picture.set_paintable(gtk::gdk::Paintable::NONE);
    });
    frame.add_overlay(&poster);
    let tint = gtk::Box::builder().css_classes(["pref-scene-shade"]).build();
    let scrim = gtk::Revealer::builder()
        .child(&tint)
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(165)
        .build();
    darken.bind_property("active", &scrim, "reveal-child").sync_create().build();
    frame.add_overlay(&scrim);
    if let Some(stats) = shell.get::<crate::features::system::Stats>() {
        let sample = crate::features::overlay::resources::page(&stats, 0);
        sample.set_halign(gtk::Align::Start);
        sample.add_css_class("pref-scene-sample");
        opacity.bind_property("value", &sample, "opacity").sync_create().build();
        frame.add_overlay(&sample);
    }
    frame
}

/// Use the real player and seek controls. Only the mapped timeline follows
/// playback, and both previews use the same CAVA feed as the desktop.
pub(super) fn music(shell: &Shell, toggle: &gtk::Switch) -> gtk::Box {
    let stage = column("pref-music");
    let s = shell.clone();
    let switch = toggle.clone();
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let h_map = handler.clone();
    stage.connect_map(move |stage| {
        if stage.first_child().is_some() {
            return;
        }
        let Some(media) = s.get::<Media>() else { return };
        let player = rail::desktop::player(&s, true);
        let empty = label(t!("Play some music to try the player"), "pref-hint");
        empty.set_halign(gtk::Align::Center);
        let tracks =
            gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(180).build();
        for (id, wave) in [("plain", false), ("wave", true)] {
            let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
            slot.append(&miku::timeline(&s, media.clone(), wave));
            tracks.add_named(&slot, Some(id));
        }
        let weak = tracks.downgrade();
        let choose = move |b: &gtk::Switch| {
            if let Some(stack) = weak.upgrade() {
                stack.set_visible_child_name(if b.is_active() { "wave" } else { "plain" });
            }
        };
        choose(&switch);
        if let Some(old) = h_map.borrow_mut().replace(switch.connect_active_notify(choose)) {
            switch.disconnect(old);
        }
        player.bind_property("visible", &tracks, "visible").sync_create().build();
        player.bind_property("visible", &empty, "visible").invert_boolean().sync_create().build();
        stage.append(&player);
        stage.append(&tracks);
        stage.append(&empty);
    });
    let switch_unmap = toggle.downgrade();
    stage.connect_unmap(move |stage| {
        if let Some(id) = handler.borrow_mut().take()
            && let Some(sw) = switch_unmap.upgrade()
        {
            sw.disconnect(id);
        }
        super::clear(stage);
    });
    stage
}

pub(super) fn grades(shell: &Shell) -> (gtk::Widget, Input) {
    let card = column("pref-goals");
    let line = gtk::Box::builder().spacing(8).build();
    let title = label(t!("Activity levels"), "pref-subtitle");
    title.set_hexpand(true);
    let total = label("", "pref-total");
    line.append(&title);
    line.append(&total);
    card.append(&line);
    card.append(&label(t!("How many tasks to complete in a day for each level"), "pref-hint"));

    let row = gtk::Box::builder().homogeneous(true).spacing(8).build();
    let meters = rank::LETTERS.map(|_| Meter::new());
    let entries = std::array::from_fn(|i| {
        let grade = column("pref-grade");
        let title = label(rank::LETTERS[i], "pref-letter");
        title.set_xalign(0.5);
        let input = gtk::Entry::builder()
            .width_chars(2)
            .max_width_chars(5)
            .input_purpose(gtk::InputPurpose::Digits)
            .css_classes(["pref-entry"])
            .build();
        gtk::prelude::EditableExt::set_alignment(&input, 0.5);
        input.update_property(&[gtk::accessible::Property::Label(rank::LETTERS[i])]);
        grade.append(&title);
        grade.append(&meters[i]);
        grade.append(&input);
        row.append(&grade);
        input
    });
    card.append(&row);
    let next = label("", "pref-hint");
    card.append(&next);
    if let Some(agenda) = shell.get::<Agenda>() {
        let fields = entries.each_ref().map(|e| e.downgrade());
        let weak = Rc::downgrade(&agenda);
        let update = move || {
            let Some(agenda) = weak.upgrade() else { return glib::ControlFlow::Break };
            let done = agenda.completed();
            let available = agenda.has_tasks();
            let stale = if agenda.todoist_status() == Status::Stale { t!("  ·  from cache") } else { "" };
            if available {
                total.set_label(&t!("Completed today  {}{}", done, stale));
            } else {
                total.set_label(t!("No task data"));
            }
            let mut remaining = None;
            let mut previous = 0;
            let mut valid = true;
            for (i, field) in fields.iter().enumerate() {
                let Some(entry) = field.upgrade() else { return glib::ControlFlow::Break };
                let n = entry.text().trim().parse::<u32>().unwrap_or_default() as usize;
                let ok = n > previous;
                valid &= ok;
                previous = n;
                power::set_class(&entry, "error", !ok);
                if let Some(slot) = entry.parent() {
                    power::set_class(&slot, "reached", available && ok && n <= done);
                }
                meters[i].animate_to(if available && ok { (done as f64 / n as f64).min(1.) } else { 0. });
                if remaining.is_none() && n > done {
                    remaining = Some(t!("Left to reach {}  {}", rank::LETTERS[i], n - done));
                }
            }
            power::set_class(&next, "error", !valid);
            next.set_label(if !valid {
                t!("Enter positive numbers in ascending order")
            } else if available {
                remaining.as_deref().unwrap_or(t!("All levels reached"))
            } else {
                t!("Progress appears once tasks are loaded")
            });
            glib::ControlFlow::Continue
        };
        for e in &entries {
            let update = update.clone();
            e.connect_changed(move |_| {
                update();
            });
        }
        let on_map = update.clone();
        card.connect_map(move |_| {
            on_map();
        });
        let card_weak = card.downgrade();
        agenda.connect_changed(move || {
            let Some(card) = card_weak.upgrade() else { return glib::ControlFlow::Break };
            if !card.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            update()
        });
    }
    (card.upcast(), Input::Grades(entries))
}
