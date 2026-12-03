//! The styles picker: every style on disk with its emblem and title. Applying a
//! style keeps the panel open, so the user can flip through them.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{gdk, glib, prelude::*};

use super::{DEFAULT_EMBLEM, cycle_focus, mirror_focus, non_empty, swallow_repeats};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::style::{self, Meta};
use crate::widgets::Reveal;

const MARK: &str = "◆";

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    title: String,
    emblem: String,
    broken: bool,
}

struct Picker {
    shell: Shell,
    list: gtk::Box,
    entries: RefCell<Vec<Entry>>,
    rows: RefCell<Vec<gtk::Button>>,
}

pub fn panel(shell: &Shell) -> Panel {
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["styles-list"])
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section"])
        .build();
    content.append(
        &gtk::Label::builder()
            .label("様式 · STYLES")
            .xalign(0.0)
            .css_classes(["section-title"])
            .build(),
    );
    content.append(&list);
    let panel = Panel::new(shell, "styles", Placement::TopLeft, Reveal::Down, &content);
    mirror_focus(panel.window(), "style-row");
    // Every apply reloads the CSS and replays the wallpaper transition.
    swallow_repeats(panel.window());

    let picker = Rc::new(Picker {
        shell: shell.clone(),
        list,
        entries: RefCell::default(),
        rows: RefCell::default(),
    });
    let p = picker.clone();
    panel.connect_opened(move || p.refresh());

    let keys = gtk::EventControllerKey::new();
    let p = picker.clone();
    keys.connect_key_pressed(move |_, key, _, _| p.key(key));
    content.add_controller(keys);

    let weak = Rc::downgrade(&picker);
    shell.style().connect_changed(move |_| match weak.upgrade() {
        Some(picker) => {
            picker.mark_current();
            // A switch from outside (`msg style`) moves the focus along, or .selected
            // and Enter would stay on the old row.
            if picker.list.is_mapped()
                && let Some(row) = picker.current_row()
            {
                row.grab_focus();
            }
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    panel
}

impl Picker {
    /// Re-reads the styles (the panel may have been closed while styles changed on
    /// disk) and focuses the current one.
    fn refresh(&self) {
        let entries: Vec<Entry> = self.shell.style().list().into_iter().map(read_entry).collect();
        if *self.entries.borrow() != entries {
            self.rebuild(&entries);
            *self.entries.borrow_mut() = entries;
        }
        self.mark_current();
        let current = self.current_row();
        if let Some(row) = current.or_else(|| self.rows.borrow().first().cloned()) {
            row.grab_focus();
        }
    }

    fn rebuild(&self, entries: &[Entry]) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let rows: Vec<gtk::Button> = entries.iter().map(|e| row(&self.shell, e)).collect();
        for row in &rows {
            self.list.append(row);
        }
        if rows.is_empty() {
            let empty = gtk::Label::builder()
                .label("No styles found")
                .xalign(0.0)
                .css_classes(["dim", "styles-empty"])
                .build();
            self.list.append(&empty);
        }
        *self.rows.borrow_mut() = rows;
    }

    fn mark_current(&self) {
        let current = self.shell.style().current();
        for (row, entry) in self.rows.borrow().iter().zip(self.entries.borrow().iter()) {
            if entry.name == current {
                row.add_css_class("active");
            } else {
                row.remove_css_class("active");
            }
        }
    }

    fn current_row(&self) -> Option<gtk::Button> {
        let rows = self.rows.borrow();
        rows.iter().find(|r| r.has_css_class("active")).cloned()
    }

    fn key(&self, key: gdk::Key) -> glib::Propagation {
        let step = match key {
            gdk::Key::Down | gdk::Key::Tab => 1,
            gdk::Key::Up | gdk::Key::ISO_Left_Tab => -1,
            // GTK would move focus sideways out of the list and lose the selection.
            gdk::Key::Left | gdk::Key::Right => return glib::Propagation::Stop,
            _ => return glib::Propagation::Proceed,
        };
        let rows = self.rows.borrow().clone();
        cycle_focus(&rows, step);
        glib::Propagation::Stop
    }
}

fn read_entry(name: String) -> Entry {
    let path = style::styles_dir().join(&name).join("meta.toml");
    let meta = match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str::<Meta>(&text).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Meta::default()),
        Err(e) => Err(e.to_string()),
    };
    match meta {
        Ok(meta) => Entry { name, title: meta.title, emblem: meta.emblem, broken: false },
        Err(e) => {
            log::debug!("style `{name}`: meta.toml: {e}");
            Entry { name, title: String::new(), emblem: String::new(), broken: true }
        }
    }
}

fn row(shell: &Shell, entry: &Entry) -> gtk::Button {
    let glyph = non_empty(&entry.emblem).unwrap_or(DEFAULT_EMBLEM);
    let emblem = gtk::Label::builder()
        .label(glyph)
        .css_classes(["display", "style-row-emblem"])
        .build();
    // A title that opens with the emblem ("雪 Yuki") would show it twice.
    let title_text = match entry.title.trim_start().strip_prefix(glyph) {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => rest,
        _ => entry.title.as_str(),
    };
    let title = gtk::Label::builder()
        .label(if entry.broken {
            "Error in meta.toml"
        } else {
            non_empty(title_text).unwrap_or(&entry.name)
        })
        .xalign(0.0)
        .css_classes(["style-row-title"])
        .build();
    if entry.broken {
        title.add_css_class("urgent");
    }
    let name = gtk::Label::builder()
        .label(&entry.name)
        .xalign(0.0)
        .css_classes(["dim", "style-row-name"])
        .build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    text.append(&title);
    text.append(&name);
    let mark = gtk::Label::builder()
        .label(MARK)
        .valign(gtk::Align::Center)
        .css_classes(["style-row-mark"])
        .build();
    let content = gtk::Box::builder().css_classes(["style-row-box"]).build();
    content.append(&emblem);
    content.append(&text);
    content.append(&mark);

    let button = gtk::Button::builder().child(&content).css_classes(["row", "style-row"]).build();
    let (shell, name) = (shell.clone(), entry.name.clone());
    button.connect_clicked(move |_| {
        // The current style stays as it is: applying it again reloads everything.
        if name == shell.style().current() {
            return;
        }
        if let Err(e) = shell.style().apply(&name) {
            log::warn!("{e}");
        }
    });
    button
}
