//! Style badge and styles picker; the session menu (lock, log out, suspend, reboot,
//! power off).

mod pop;
mod power;
mod styles;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, glib, graphene, prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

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
        let pair = s.style().meta().pair.clone().filter(|_| g.current_button() == gdk::BUTTON_PRIMARY);
        let result = match pair {
            Some(pair) => s.style().apply(&pair),
            None => {
                place_under(&s, g.widget().as_ref());
                s.toggle_panel("styles")
            }
        };
        if let Err(e) = result {
            log::warn!("{e}");
        }
    });
    badge.add_controller(click);

    // Every switch reloads the CSS, recolours kitty and replays the wallpaper
    // transition. The first notch of a flick switches at once; the rest add up and
    // switch once, when the wheel has rested for 250 ms.
    let s = shell.clone();
    let pending = Rc::new(Cell::new(0));
    let burst = Rc::new(RefCell::new(None::<glib::SourceId>));
    on_scroll_steps(&badge, move |step| {
        if let Some(timer) = burst.take() {
            timer.remove();
            pending.set(pending.get() + step);
        } else if let Err(e) = s.style().cycle(step) {
            log::warn!("{e}");
        }
        let (s, pending, b) = (s.clone(), pending.clone(), burst.clone());
        let id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
            // The source is gone once it fired; only forget its id.
            b.take();
            let steps = pending.replace(0);
            if steps != 0
                && let Err(e) = s.style().cycle(steps)
            {
                log::warn!("{e}");
            }
        });
        *burst.borrow_mut() = Some(id);
    });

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
        Some(pair) => format!("{title}\nClick: {pair}\nRight click: all styles · scroll: next"),
        None => title.to_owned(),
    };
    badge.set_tooltip_text(Some(&tip));
}

/// Moves the styles picker under `badge`, flush with the badge's edge on the side of
/// the screen it is on: the badge may sit anywhere in the bar.
fn place_under(shell: &Shell, badge: Option<&gtk::Widget>) {
    let (Some(badge), Ok(panel)) = (badge, shell.panel("styles")) else { return };
    let Some(bar) = badge.root().and_downcast::<gtk::Window>() else { return };
    let Some(point) = badge.compute_point(&bar, &graphene::Point::new(0.0, 0.0)) else { return };
    let monitor = bar.surface().and_then(|s| badge.display().monitor_at_surface(&s));
    let Some(width) = monitor.map(|m| m.geometry().width()) else { return };
    let left = bar.margin(Edge::Left) + point.x() as i32;
    let right = width - left - badge.width();
    let window = panel.window();
    let near_left = left < right;
    window.set_anchor(Edge::Left, near_left);
    window.set_anchor(Edge::Right, !near_left);
    window.set_margin(Edge::Left, if near_left { left.max(0) } else { 0 });
    window.set_margin(Edge::Right, if near_left { 0 } else { right.max(0) });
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

/// Drops auto-repeated Enter and Space in `window`: a held key presses the focused
/// button once. A repeat comes after the repeat delay, so it would also pass the
/// session menu's double-press guard.
fn swallow_repeats(window: &gtk::Window) {
    // Keycode of the activation key that is down.
    let held = Rc::new(Cell::new(None));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let h = held.clone();
    keys.connect_key_pressed(move |_, key, code, _| {
        use gdk::Key;
        let activates = matches!(
            key,
            Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space | Key::KP_Space
        );
        if activates && h.replace(Some(code)) == Some(code) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    let h = held.clone();
    keys.connect_key_released(move |_, _, code, _| {
        if h.get() == Some(code) {
            h.set(None);
        }
    });
    window.add_controller(keys);
    // Without keyboard focus the release goes elsewhere.
    window.connect_is_active_notify(move |_| held.set(None));
}
