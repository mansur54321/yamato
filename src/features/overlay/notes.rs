//! "Notes": a text area saved to `~/.local/state/yamato/notes.txt` (quickshell
//! ii's notes.txt holds the same text). Lines starting with "- " get a copy
//! button on the right.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib, prelude::*};

use crate::util::{self, Subscribers};

/// Saved this long after the last change, and when the overlay closes.
const SAVE_DELAY: Duration = Duration::from_millis(500);
const COPIED_FOR: Duration = Duration::from_millis(700);
const COPY_SIZE: i32 = 20;
const COPY_MARGIN: i32 = 10;
const PLACEHOLDER: &str = m!("Write a note…\nStart a line with “- ” to copy it quickly.");

fn path() -> PathBuf {
    util::state_dir().join("notes.txt")
}

/// The text of a "- item" line (`^\s*-\s+(.*\S)\s*$`).
fn bullet(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('-')?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim()).filter(|t| !t.is_empty())
}

struct CopyEntry {
    line: i32,
    x: i32,
    y: i32,
    text: Rc<RefCell<String>>,
    button: gtk::Button,
}

struct Notes {
    view: gtk::TextView,
    status: gtk::Label,
    placeholder: gtk::Label,
    /// Reused copy buttons for "- item" lines so typing does not destroy/recreate widgets.
    copies: RefCell<Vec<CopyEntry>>,
    pending: RefCell<Option<glib::SourceId>>,
    layout_queued: Cell<bool>,
}

pub fn build(closed: &Subscribers<()>) -> gtk::Widget {
    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(24)
        .right_margin(24 + COPY_SIZE)
        .top_margin(24)
        .bottom_margin(24)
        .css_classes(["overlay-notes"])
        .build();
    view.buffer().set_text(&std::fs::read_to_string(path()).unwrap_or_default());
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&view)
        .build();
    let placeholder = gtk::Label::builder()
        .label(crate::i18n::tr(PLACEHOLDER))
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_start(24)
        .margin_top(24)
        .can_target(false)
        .css_classes(["dim"])
        .build();
    let stack = gtk::Overlay::builder().child(&scroll).vexpand(true).build();
    stack.add_overlay(&placeholder);
    let status = gtk::Label::builder().xalign(1.0).css_classes(["dim", "overlay-notes-status"]).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["overlay-notes-box"]).build();
    root.append(&stack);
    root.append(&status);

    let notes = Rc::new(Notes {
        view: view.clone(),
        status,
        placeholder,
        copies: RefCell::default(),
        pending: RefCell::default(),
        layout_queued: Cell::new(false),
    });
    notes.placeholder.set_visible(view.buffer().char_count() == 0);
    notes.queue_layout();

    let weak = Rc::downgrade(&notes);
    view.buffer().connect_changed(move |buffer| {
        let Some(notes) = weak.upgrade() else { return };
        notes.placeholder.set_visible(buffer.char_count() == 0);
        notes.status.set_label(t!("Saving…"));
        if let Some(id) = notes.pending.take() {
            id.remove();
        }
        let weak = Rc::downgrade(&notes);
        notes.pending.replace(Some(glib::timeout_add_local_once(SAVE_DELAY, move || {
            if let Some(notes) = weak.upgrade() {
                notes.pending.take();
                notes.save();
            }
        })));
        notes.queue_layout();
    });
    let weak = Rc::downgrade(&notes);
    view.buffer().connect_mark_set(move |buffer, _, mark| {
        if let Some(notes) = weak.upgrade()
            && (*mark == buffer.get_insert() || *mark == buffer.selection_bound())
        {
            notes.update_visibility();
        }
    });
    let focus = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(&notes);
    focus.connect_enter(move |_| {
        if let Some(notes) = weak.upgrade() {
            notes.update_visibility();
        }
    });
    let weak = Rc::downgrade(&notes);
    focus.connect_leave(move |_| {
        if let Some(notes) = weak.upgrade() {
            notes.update_visibility();
        }
    });
    view.add_controller(focus);
    // Wrapping moves the lines when the width changes; a flat drawing area
    // under the text reports it.
    let probe = gtk::DrawingArea::builder().hexpand(true).build();
    let weak = Rc::downgrade(&notes);
    probe.connect_resize(move |_, _, _| {
        if let Some(notes) = weak.upgrade() {
            notes.queue_layout();
        }
    });
    root.append(&probe);
    let weak = Rc::downgrade(&notes);
    closed.add(move |_| {
        let Some(notes) = weak.upgrade() else { return glib::ControlFlow::Break };
        if let Some(id) = notes.pending.take() {
            id.remove();
            notes.save();
        }
        glib::ControlFlow::Continue
    });
    root.upcast()
}

impl Notes {
    fn save(&self) {
        let buffer = self.view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        let weak = self.status.downgrade();
        let save_path = path();
        let dir = util::state_dir();
        glib::spawn_future_local(async move {
            let err = gio::spawn_blocking(move || {
                let _ = std::fs::create_dir_all(&dir);
                util::write_atomic(&save_path, text.as_bytes()).map_err(|e| (save_path, e.to_string()))
            })
            .await;
            let Some(status) = weak.upgrade() else { return };
            match err {
                Ok(Ok(())) => status.set_label(t!("Saved")),
                Ok(Err((p, e))) => {
                    log::warn!("overlay: {}: {e}", p.display());
                    status.set_label(t!("Could not save"));
                }
                Err(_) => status.set_label(t!("Could not save")),
            }
        });
    }

    /// Lines are measured once GTK has laid the new text out.
    fn queue_layout(self: &Rc<Self>) {
        if self.layout_queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(notes) = weak.upgrade() {
                notes.layout_queued.set(false);
                notes.place_copies();
            }
        });
    }

    fn place_copies(&self) {
        let view = &self.view;
        let buffer = view.buffer();
        let (x, _) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, view.width() - COPY_MARGIN - COPY_SIZE, 0);
        let nx = x.max(0);
        let mut copies = self.copies.borrow_mut();
        let mut idx = 0;
        for line in 0..buffer.line_count() {
            let Some(start) = buffer.iter_at_line(line) else { continue };
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            let text = buffer.text(&start, &end, false);
            let Some(item) = bullet(&text) else { continue };
            let rect = view.iter_location(&start);
            let ny = rect.y() + (rect.height() - COPY_SIZE) / 2;
            if let Some(entry) = copies.get_mut(idx) {
                entry.line = line;
                if *entry.text.borrow() != item {
                    *entry.text.borrow_mut() = item.to_owned();
                }
                if entry.x != nx || entry.y != ny {
                    entry.x = nx;
                    entry.y = ny;
                    view.move_overlay(&entry.button, nx, ny);
                }
            } else {
                let shared = Rc::new(RefCell::new(item.to_owned()));
                let button = copy_button(shared.clone());
                view.add_overlay(&button, nx, ny);
                copies.push(CopyEntry { line, x: nx, y: ny, text: shared, button });
            }
            idx += 1;
        }
        while copies.len() > idx {
            if let Some(removed) = copies.pop() {
                view.remove(&removed.button);
            }
        }
        drop(copies);
        self.update_visibility();
    }

    /// The button of a line under the caret or the selection hides while typing.
    fn update_visibility(&self) {
        let buffer = self.view.buffer();
        let (a, b) = buffer
            .selection_bounds()
            .unwrap_or_else(|| (buffer.iter_at_mark(&buffer.get_insert()), buffer.iter_at_mark(&buffer.get_insert())));
        let (first, last) = (a.line().min(b.line()), a.line().max(b.line()));
        let focused = self.view.has_focus();
        for entry in self.copies.borrow().iter() {
            entry.button.set_visible(!(focused && (first..=last).contains(&entry.line)));
        }
    }
}

fn copy_button(text: Rc<RefCell<String>>) -> gtk::Button {
    let glyph = util::icon("content_copy");
    let button = gtk::Button::builder()
        .child(&glyph)
        .tooltip_text(t!("Copy"))
        .focus_on_click(false)
        .css_classes(["overlay-copy"])
        .build();
    button.connect_clicked(move |b| {
        b.clipboard().set_text(&text.borrow());
        glyph.set_label("check");
        let glyph = glyph.clone();
        glib::timeout_add_local_once(COPIED_FOR, move || glyph.set_label("content_copy"));
    });
    button
}

#[cfg(test)]
mod tests {
    use super::bullet;

    #[test]
    fn bullets() {
        assert_eq!(bullet("  - buy milk  "), Some("buy milk"));
        assert_eq!(bullet("-\tx"), Some("x"));
        assert_eq!(bullet("-x"), None);
        assert_eq!(bullet("- "), None);
        assert_eq!(bullet("text - no"), None);
    }
}
