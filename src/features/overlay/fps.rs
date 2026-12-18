//! "MangoHud FPS": sets `fps_limit=` in `~/.config/MangoHud/MangoHud.conf`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::{glib, prelude::*};

use crate::util;

const PLACEHOLDER: &str = m!("FPS limit");
const INVALID: &str = m!("Enter a whole number");
/// How long the button shows the outcome.
const FEEDBACK: Duration = Duration::from_secs(1);

pub fn build() -> gtk::Widget {
    let entry = gtk::Entry::builder()
        .placeholder_text(crate::i18n::tr(PLACEHOLDER))
        .input_purpose(gtk::InputPurpose::Digits)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let glyph = util::icon("save");
    let apply = gtk::Button::builder()
        .child(&glyph)
        .tooltip_text(t!("Apply"))
        .sensitive(false)
        .valign(gtk::Align::Center)
        .css_classes(["icon-button", "overlay-apply"])
        .build();
    let root = gtk::Box::builder().css_classes(["overlay-fps"]).valign(gtk::Align::Center).build();
    root.append(&entry);
    root.append(&apply);

    // While the outcome shows, the button stays off.
    let busy = Rc::new(Cell::new(false));
    let b = busy.clone();
    entry.connect_changed(glib::clone!(
        #[weak]
        apply,
        move |e| apply.set_sensitive(!b.get() && !e.text().trim().is_empty())
    ));
    let run = {
        let (entry, apply, glyph) = (entry.clone(), apply.clone(), glyph.clone());
        move || {
            if busy.get() || entry.text().trim().is_empty() {
                return;
            }
            let ok = match entry.text().trim().parse::<u32>() {
                Ok(n) => match set_fps_limit(n) {
                    Ok(()) => {
                        util::spawn_argv(&["pkill", "-SIGUSR2", "mangohud"]);
                        true
                    }
                    Err(e) => {
                        log::warn!("overlay: {}: {e}", mangohud_conf().display());
                        false
                    }
                },
                Err(_) => {
                    entry.set_placeholder_text(Some(crate::i18n::tr(INVALID)));
                    false
                }
            };
            busy.set(true);
            glyph.set_label(if ok { "check" } else { "close" });
            apply.set_sensitive(false);
            entry.set_text("");
            let (entry, glyph, busy) = (entry.clone(), glyph.clone(), busy.clone());
            glib::timeout_add_local_once(FEEDBACK, move || {
                busy.set(false);
                glyph.set_label("save");
                entry.set_placeholder_text(Some(crate::i18n::tr(PLACEHOLDER)));
            });
        }
    };
    let r = run.clone();
    entry.connect_activate(move |_| r());
    apply.connect_clicked(move |_| run());
    root.upcast()
}

fn mangohud_conf() -> PathBuf {
    glib::user_config_dir().join("MangoHud/MangoHud.conf")
}

/// Running games pick the change up themselves.
fn set_fps_limit(n: u32) -> std::io::Result<()> {
    let path = mangohud_conf();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, with_fps_limit(&text, n))
}

fn with_fps_limit(text: &str, n: u32) -> String {
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            let key = l.trim_start().strip_prefix("fps_limit").map(str::trim_start);
            if key.is_some_and(|rest| rest.starts_with('=')) {
                found = true;
                format!("fps_limit={n}")
            } else {
                l.to_owned()
            }
        })
        .collect();
    if !found {
        out.push(format!("fps_limit={n}"));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_limit_is_replaced_or_appended() {
        assert_eq!(with_fps_limit("legacy_layout=0\nfps_limit=60\n", 144), "legacy_layout=0\nfps_limit=144\n");
        assert_eq!(with_fps_limit("", 30), "fps_limit=30\n");
        assert_eq!(with_fps_limit("fps_limit_method=late\n", 30), "fps_limit_method=late\nfps_limit=30\n");
    }
}
