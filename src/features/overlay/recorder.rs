//! "Recorder": screenshots and screen recordings through yamato-shot and
//! yamato-record, and the recordings folder.

use std::rc::Rc;
use std::time::Duration;

use gtk::{glib, prelude::*};

use crate::util;

/// The overlay fades out before the capture starts, so it is not in the picture.
const CLOSE_DELAY: Duration = Duration::from_millis(300);

const ACTIONS: [(&str, &str, &[&str]); 4] = [
    ("screenshot_region", "Screenshot region", &["yamato-shot", "region"]),
    ("screenshot_monitor", "Screenshot", &["yamato-shot", "output"]),
    ("screen_record", "Record region with sound", &["yamato-record", "region-sound"]),
    ("videocam", "Record screen with sound", &["yamato-record", "full"]),
];

pub fn build(close: Rc<dyn Fn()>) -> gtk::Widget {
    let buttons = gtk::Box::builder()
        .homogeneous(true)
        .halign(gtk::Align::Center)
        .css_classes(["overlay-recorder-buttons"])
        .build();
    for (icon, tip, argv) in ACTIONS {
        let button = gtk::Button::builder()
            .child(&util::icon(icon))
            .tooltip_text(tip)
            .css_classes(["overlay-round"])
            .build();
        let close = close.clone();
        button.connect_clicked(move |_| {
            close();
            glib::timeout_add_local_once(CLOSE_DELAY, move || util::spawn_argv(argv));
        });
        buttons.append(&button);
    }

    let folder = gtk::Box::builder().halign(gtk::Align::Center).build();
    folder.append(&util::icon("animated_images"));
    folder.append(&gtk::Label::new(Some("Open recordings folder")));
    let open = gtk::Button::builder()
        .child(&folder)
        .halign(gtk::Align::Center)
        .css_classes(["overlay-pill"])
        .build();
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
