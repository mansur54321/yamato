//! One chooser for the shortcuts, quick controls and the game overlay.

use super::Recording;
use crate::{
    app::Shell,
    panel::{Panel, Placement},
    util,
    widgets::Reveal,
};
use gtk::{glib, prelude::*};
use std::{cell::Cell, rc::Rc};

const TARGETS: [(&str, &str, &str); 2] =
    [("full", "desktop_windows", m!("Entire screen")), ("region", "screenshot_region", m!("Area"))];
const SOUND: [(&str, &str, &str); 4] = [
    ("none", "volume_off", m!("No sound")),
    ("system", "volume_up", m!("System sound")),
    ("mic", "mic", m!("Microphone")),
    ("both", "spatial_audio", m!("System and microphone")),
];

pub(super) fn init(shell: &Shell, rec: &Rc<Recording>) {
    let desired = Rc::new(Cell::new(None));
    let (target, status) = (desired.clone(), rec.clone());
    shell.register_panel("recorder", move |s| build(s, &status, &target));
    shell.register_command("recorder", "[full|region]  choose capture area and sound", move |s, args| {
        let preset = match args {
            [] => None,
            [mode] => Some(TARGETS.iter().position(|t| t.0 == mode).ok_or("expected full or region")?),
            _ => return Err("expected full or region".into()),
        };
        desired.set(preset);
        s.open_panel("recorder").map(|_| String::new())
    });
}

fn choices<const N: usize>(items: [(&str, &str, &str); N]) -> [gtk::ToggleButton; N] {
    let buttons = items.map(|(_, glyph, label)| {
        let label = crate::i18n::tr(label);
        let row = gtk::Box::builder().spacing(9).build();
        row.append(&util::icon(glyph));
        row.append(&gtk::Label::new(Some(label)));
        let b = gtk::ToggleButton::builder().child(&row).hexpand(true).css_classes(["capture-pick"]).build();
        b.update_property(&[gtk::accessible::Property::Label(label)]);
        util::set_pointer(&b);
        b
    });
    for button in buttons.iter().skip(1) {
        button.set_group(Some(&buttons[0]));
    }
    buttons
}

fn build(shell: &Shell, rec: &Rc<Recording>, desired: &Rc<Cell<Option<usize>>>) -> Panel {
    let root =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(13).css_classes(["capture-dialog"]).build();
    let header = gtk::Box::builder().spacing(10).build();
    header.append(&util::icon("videocam"));
    let title =
        gtk::Label::builder().label(t!("Screen recording")).hexpand(true).xalign(0.).css_classes(["panel-title"]).build();
    header.append(&title);
    let close = gtk::Button::builder()
        .child(&util::icon("close"))
        .css_classes(["icon-button"])
        .tooltip_text(t!("Close · Esc"))
        .build();
    util::set_pointer(&close);
    header.append(&close);
    root.append(&header);
    let options = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
    let targets = choices(TARGETS);
    let row = gtk::Box::builder().spacing(6).homogeneous(true).css_classes(["capture-area-row"]).build();
    for b in &targets {
        row.append(b);
    }
    targets[0].set_active(true);
    options.append(&row);
    options.append(&gtk::Label::builder().label(t!("Sound")).xalign(0.).css_classes(["section-title"]).build());
    let sounds = choices(SOUND);
    let grid = gtk::Grid::builder().column_homogeneous(true).row_spacing(6).column_spacing(6).build();
    for (i, b) in sounds.iter().enumerate() {
        grid.attach(b, i as i32 % 2, i as i32 / 2, 1, 1);
    }
    sounds[1].set_active(true);
    options.append(&grid);
    root.append(&options);

    let run = gtk::Button::builder().css_classes(["capture-go"]).build();
    let line = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
    let icon = util::icon("fiber_manual_record");
    let label = gtk::Label::new(None);
    line.append(&icon);
    line.append(&label);
    run.set_child(Some(&line));
    util::set_pointer(&run);
    root.append(&run);
    let panel = Panel::new(shell, "recorder", Placement::TopCenter, Reveal::Down, &root);
    let p = panel.clone();
    close.connect_clicked(move |_| p.close());

    let refresh = {
        let (weak, status, region) = (run.downgrade(), Rc::downgrade(rec), targets[1].downgrade());
        move || {
            let (Some(button), Some(status), Some(region)) = (weak.upgrade(), status.upgrade(), region.upgrade())
            else {
                return glib::ControlFlow::Break;
            };
            let active = status.active();
            options.set_visible(!active);
            if active {
                title.set_label(&t!("Recording  ·  {}", status.elapsed_text()));
            } else {
                title.set_label(t!("Screen recording"));
            }
            let text = if active {
                t!("Stop and save")
            } else if region.is_active() {
                t!("Select area")
            } else {
                t!("Start recording")
            };
            icon.set_label(if active { "stop" } else { "fiber_manual_record" });
            label.set_label(text);
            button.update_property(&[gtk::accessible::Property::Label(text)]);
            crate::features::power::set_class(&button, "active", active);
            glib::ControlFlow::Continue
        }
    };
    let sync = refresh.clone();
    targets[1].connect_toggled(move |_| {
        sync();
    });
    let sync = refresh.clone();
    rec.changed.add(move |_| sync());

    let choice = desired.clone();
    let (buttons, action) = (targets.clone(), run.clone());
    panel.connect_opened(move || {
        if let Some(i) = choice.take() {
            buttons[i].set_active(true);
        }
        refresh();
        action.grab_focus();
    });
    // Wait for unmap, not a fixed delay. Neither the chooser nor its closing
    // transition should appear in frame one, even on slow compositors.
    let pending = Rc::new(Cell::new(None));
    let (next, p, status) = (pending.clone(), panel.clone(), rec.clone());
    run.connect_clicked(move |_| {
        if status.active() {
            util::spawn_argv(&["yamato-record", "stop"]);
        } else {
            let target = targets.iter().position(|b| b.is_active()).unwrap_or(0);
            let sound = sounds.iter().position(|b| b.is_active()).unwrap_or(0);
            next.set(Some((TARGETS[target].0, SOUND[sound].0)));
        }
        p.close();
    });
    panel.connect_hidden(move || {
        if let Some((area, sound)) = pending.take() {
            util::spawn_argv(&["yamato-record", area, sound]);
        }
    });
    panel
}
