//! Style badge and styles picker; the session menu (lock, log out, suspend, reboot,
//! power off).

mod pop;
mod power;
mod styles;
mod carousel;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;

use super::workspaces::on_scroll_steps;
use pop::PopBin;

/// Badge glyph for a style without an emblem.
const DEFAULT_EMBLEM: &str = "様";

pub fn init(shell: &Shell) {
    shell.register_panel("styles", styles::panel);
    shell.register_panel("session", power::panel);
}

pub fn style_badge(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let emblem = gtk::Label::builder().css_classes(["display", "style-emblem"]).build();
    let badge = PopBin::new(&emblem);
    badge.set_css_classes(&["module", "style_badge"]);
    show_style(shell, &badge, &emblem);

    let click = gtk::GestureClick::builder().button(0).build();
    let s = shell.clone();
    // On press: the same press takes keyboard focus away from an open picker,
    // which closes it, so toggling on release would open it again.
    click.connect_pressed(move |g, _, _, _| {
        let pair = s.style().meta().pair.clone().filter(|_| g.current_button() == gdk::BUTTON_MIDDLE);
        let result = match pair {
            Some(pair) => s.style().apply(&pair),
            None => s.toggle_panel("styles"),
        };
        if let Err(e) = result {
            log::warn!("{e}");
        }
    });
    badge.add_controller(click);

    let s = shell.clone();
    on_scroll_steps(&badge, move |step| styles::scroll(&s, step));

    let (weak_badge, weak_emblem) = (badge.downgrade(), emblem.downgrade());
    let s = shell.clone();
    shell.style().connect_changed(move |_| {
        let (Some(badge), Some(emblem)) = (weak_badge.upgrade(), weak_emblem.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        show_style(&s, &badge, &emblem);
        badge.pop();
        glib::ControlFlow::Continue
    });
    badge.upcast()
}

fn show_style(shell: &Shell, badge: &PopBin, emblem: &gtk::Label) {
    let meta = shell.style().meta();
    emblem.set_label(non_empty(&meta.emblem).unwrap_or(DEFAULT_EMBLEM));
    let name = shell.style().current();
    let title = non_empty(&meta.title).unwrap_or(&name);
    let tip = match &meta.pair {
        Some(pair) => format!("{title}\nТемы  ·  Super+Alt+W\nСредняя кнопка — {pair}"),
        None => title.to_owned(),
    };
    badge.set_tooltip_text(Some(&tip));
}

fn non_empty(s: &str) -> Option<&str> {
    Some(s.trim()).filter(|s| !s.is_empty())
}

/// Moves keyboard focus `step` places through `widgets`, wrapping around.
fn cycle_focus<W: IsA<gtk::Widget>>(widgets: &[W], step: i32) {
    let n = widgets.len() as i32;
    if n == 0 {
        return;
    }
    let next = match widgets.iter().position(|w| w.is_focus()) {
        Some(i) => (i as i32 + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    widgets[next as usize].grab_focus();
}

/// Shows the focused widget with `class` as `.selected`, so the keyboard position
/// is visible from the moment a panel opens, not only after the first key.
fn mirror_focus(window: &gtk::Window, class: &'static str) {
    let selected = RefCell::new(glib::WeakRef::<gtk::Widget>::new());
    window.connect_focus_widget_notify(move |window| {
        if let Some(old) = selected.borrow().upgrade() {
            old.remove_css_class("selected");
        }
        let focus = GtkWindowExt::focus(window).filter(|w| w.has_css_class(class));
        if let Some(widget) = &focus {
            widget.add_css_class("selected");
        }
        selected.replace(focus.map(|w| w.downgrade()).unwrap_or_default());
    });
}

/// A keyboard's initial repeat delay can exceed the confirmation interval.
/// Every activation key must be released before the next press counts.
fn swallow_repeats(window: &gtk::Window) {
    let held = Rc::new(RefCell::new(std::collections::HashSet::new()));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let h = held.clone();
    keys.connect_key_pressed(move |_, key, code, _| {
        use gdk::Key;
        let activates = matches!(
            key,
            Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space | Key::KP_Space
        );
        if (activates || power::mnemonic(key).is_some()) && !h.borrow_mut().insert(code) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    let h = held.clone();
    keys.connect_key_released(move |_, _, code, _| {
        h.borrow_mut().remove(&code);
    });
    window.add_controller(keys);
    // Without keyboard focus the release goes elsewhere.
    window.connect_is_active_notify(move |_| held.borrow_mut().clear());
}
