//! "Recorder": screenshots and screen recordings through yamato-shot and
//! yamato-record, and the recordings folder.

use std::rc::Rc;
use std::time::Duration;

use gtk::{glib, prelude::*};

use crate::util;

/// The overlay fades out before the capture starts, so it is not in the picture.
const CLOSE_DELAY: Duration = Duration::from_millis(300);

const ACTIONS: [(&str, &str, &[&str]); 4] = [
    ("screenshot_region", "Снимок области", &["yamato-shot", "region"]),
    ("screenshot_monitor", "Снимок экрана", &["yamato-shot", "output"]),
    ("screen_record", "Выбрать звук для записи области", &["yamato-msg", "recorder", "region"]),
    ("videocam", "Выбрать звук для записи экрана", &["yamato-msg", "recorder", "full"]),
];

pub fn build(close: Rc<dyn Fn()>) -> gtk::Widget {
    let buttons = gtk::Box::builder()
        .homogeneous(true)
        .hexpand(true)
        .css_classes(["overlay-recorder-buttons"])
        .build();
    for (i, (icon, tip, argv)) in ACTIONS.into_iter().enumerate() {
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let glyph = util::icon(icon);
        content.append(&glyph);
        let mode = if i < 2 { "Снимок" } else { "Видео" };
        let area = if i % 2 == 0 { "Область" } else { "Экран" };
        content.append(&gtk::Label::builder().label(mode).css_classes(["capture-mode"]).build());
        content.append(&gtk::Label::builder().label(area).css_classes(["capture-area"]).build());
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text(tip)
            .css_classes(["overlay-capture"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(tip)]);
        if i >= 2 { button.add_css_class("video"); }
        util::set_pointer(&button);
        let close = close.clone();
        button.connect_clicked(move |_| {
            close();
            glib::timeout_add_local_once(CLOSE_DELAY, move || util::spawn_argv(argv));
        });
        buttons.append(&button);
    }

    let folder = gtk::Box::builder().halign(gtk::Align::Center).build();
    folder.append(&util::icon("animated_images"));
    folder.append(&gtk::Label::new(Some("Открыть записи")));
    let open = gtk::Button::builder()
        .child(&folder)
        .halign(gtk::Align::Center)
        .css_classes(["overlay-pill"])
        .build();
    util::set_pointer(&open);
    open.connect_clicked(move |_| {
        close();
        let dir = glib::user_special_dir(glib::UserDirectory::Videos)
            .unwrap_or_else(|| glib::home_dir().join("Videos"))
            .join("Recordings");
        let _ = std::fs::create_dir_all(&dir);
        // In its own scope, so the file manager outlives a restart of yamato.
        util::spawn_argv(&["xdg-open", &dir.to_string_lossy()]);
    });

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .css_classes(["overlay-recorder"])
        .build();
    root.append(&buttons);
    root.append(&open);
    root.upcast()
}
