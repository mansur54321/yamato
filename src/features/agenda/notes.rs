//! Notes pinned to the paper wall, top right under the bar: today's coming events
//! and the nearest tasks (overdue and today's first), four at most.

use chrono::{DateTime, Local, NaiveDate};
use gtk::{glib, pango, prelude::*};

use super::data::Agenda;
use super::dates;
use super::panel::later_label;
use super::todoist::{self, When};
use crate::app::Shell;

const NOTES: usize = 4;

/// The board of notes, or None without the agenda.
pub fn board(shell: &Shell) -> Option<gtk::Widget> {
    let agenda = shell.get::<Agenda>()?;
    let board = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["yamato-paper-notes"])
        .spacing(16)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(84)
        .margin_end(56)
        .can_target(false)
        .build();
    let fill = {
        let (weak, agenda) = (board.downgrade(), agenda.clone());
        move || {
            let Some(board) = weak.upgrade() else { return glib::ControlFlow::Break };
            while let Some(child) = board.first_child() {
                board.remove(&child);
            }
            for (head, text, late) in notes(&agenda, Local::now()) {
                board.append(&note(&head, &text, late));
            }
            glib::ControlFlow::Continue
        }
    };
    fill();
    agenda.connect_changed(fill.clone());
    // Events pass and the day turns without the agenda changing.
    glib::timeout_add_seconds_local(300, fill);
    Some(board.upcast())
}

/// (head, text, late) of each note.
fn notes(agenda: &Agenda, now: DateTime<Local>) -> Vec<(String, String, bool)> {
    let today = agenda.today();
    let mut out: Vec<_> = agenda.with_events(|events| {
        events
            .iter()
            .filter(|e| !e.ended(now) && e.on(today).is_some())
            .map(|e| {
                let head = match e.starts_at() {
                    Some(at) if at > now => format!("予 {}", dates::clock(at)),
                    Some(_) => "予 now".to_owned(),
                    None => "予 all day".to_owned(),
                };
                (head, e.title.clone(), false)
            })
            .take(2)
            .collect()
    });
    let mut tasks = agenda.all_tasks();
    todoist::sort(&mut tasks, today);
    for task in tasks.into_iter().take(NOTES.saturating_sub(out.len())) {
        let (due, late) = due(task.when(), today, now);
        out.push((if due.is_empty() { "務".to_owned() } else { format!("務 {due}") }, task.content, late));
    }
    out
}

fn due(when: Option<When>, today: NaiveDate, now: DateTime<Local>) -> (String, bool) {
    match when {
        Some(When::At(at)) if at.date_naive() < today => (dates::overdue_label(at.date_naive(), today), true),
        Some(When::At(at)) if at.date_naive() > today => (later_label(at.date_naive(), today), false),
        Some(When::At(at)) => (dates::clock(at), at < now),
        Some(When::Day(day)) if day < today => (dates::overdue_label(day, today), true),
        Some(When::Day(day)) if day > today => (later_label(day, today), false),
        Some(When::Day(_)) => ("today".to_owned(), false),
        None => (String::new(), false),
    }
}

fn note(head: &str, text: &str, late: bool) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["yamato-paper-note"])
        .halign(gtk::Align::End)
        .build();
    if late {
        card.add_css_class("late");
    }
    card.append(&gtk::Label::builder().label("o").css_classes(["pin"]).build());
    card.append(&gtk::Label::builder().label(head).css_classes(["head"]).xalign(0.0).build());
    card.append(
        &gtk::Label::builder()
            .label(text)
            .css_classes(["text"])
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(3)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(22)
            .width_chars(22)
            .build(),
    );
    card
}
