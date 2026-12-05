//! On-screen display for volume, brightness, layout and style changes: a small card
//! at the bottom centre that springs up, ignores the pointer and hides by itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{cairo, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::widgets::{Meter, Reveal, RevealBin};

const VISIBLE_FOR: Duration = Duration::from_millis(1400);

struct Inner {
    shell: Shell,
    window: gtk::Window,
    reveal: RevealBin,
    anim: Anim,
    glyph: gtk::Label,
    text: gtk::Label,
    meter: Meter,
    shown: Cell<bool>,
    hide: RefCell<Option<glib::SourceId>>,
    tone: Cell<Option<&'static str>>,
}

#[derive(Clone)]
pub struct Osd(Rc<Inner>);

impl Osd {
    pub fn new(shell: &Shell) -> Self {
        let glyph = gtk::Label::builder().css_classes(["osd-glyph"]).build();
        let text = gtk::Label::builder().css_classes(["osd-text"]).xalign(0.0).build();
        let meter = Meter::new();
        meter.add_css_class("osd-meter");
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .css_classes(["osd-column"])
            .build();
        column.append(&text);
        column.append(&meter);
        let card = gtk::Box::builder().css_classes(["osd-card"]).build();
        card.append(&glyph);
        card.append(&column);
        let reveal = RevealBin::new(Reveal::Up, &card);
        reveal.set_progress(0.0);

        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-osd"])
            .child(&reveal)
            .build();
        window.set_resizable(false);
        window.init_layer_shell();
        window.set_namespace(Some("yamato-osd"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Bottom, true);
        window.set_keyboard_mode(KeyboardMode::None);
        // Click-through: an empty input region.
        window.connect_map(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });

        let osd = Osd(Rc::new(Inner {
            shell: shell.clone(),
            anim: Anim::new(&reveal, 0.0, Motion::Pop),
            window,
            reveal,
            glyph,
            text,
            meter,
            shown: Cell::new(false),
            hide: RefCell::new(None),
            tone: Cell::new(None),
        }));
        let weak = Rc::downgrade(&osd.0);
        osd.0.anim.connect_update(move |v| {
            if let Some(inner) = weak.upgrade() {
                inner.reveal.set_progress(v);
            }
        });
        let weak = Rc::downgrade(&osd.0);
        osd.0.reveal.connect_map(move |_| {
            if let Some(inner) = weak.upgrade()
                && inner.shown.get()
            {
                Osd(inner).reveal();
            }
        });
        osd
    }

    /// Shows `glyph` and `text`, plus a meter when `value` (0..1) is given.
    pub fn show(&self, glyph: &str, text: &str, value: Option<f64>) {
        let inner = &self.0;
        if let Some(tone) = inner.tone.take() {
            inner.glyph.remove_css_class(tone);
        }
        inner.glyph.set_label(glyph);
        inner.text.set_label(text);
        match value {
            Some(v) if inner.shown.get() && inner.meter.is_visible() => inner.meter.animate_to(v),
            Some(v) => {
                inner.meter.set_visible(true);
                inner.meter.set_fraction(v);
            }
            None => inner.meter.set_visible(false),
        }
        // A window unmapped from outside (output gone) never fires hide_later again.
        if !inner.window.is_visible() {
            inner.shown.set(false);
        }
        if !inner.shown.replace(true) {
            if let Some(mon) = inner.shell.focused_monitor() {
                inner.window.set_monitor(Some(&mon));
            }
            if inner.window.is_visible() && inner.reveal.is_mapped() {
                self.reveal();
            } else {
                inner.anim.jump(0.0);
                inner.window.present();
            }
        } else {
            // Subtle tactile kick on repeat steps (volume/brightness ticks).
            if inner.anim.target() >= 0.99 && !inner.anim.is_running() {
                inner.anim.impulse(0.6);
            }
            if inner.hide.borrow().is_some() {
                // Already up: the time starts over.
                self.hide_later();
            }
        }
    }

    /// Like `show` without a meter; `tone` is a class on the glyph until the next show.
    pub fn show_toned(&self, glyph: &str, text: &str, tone: &'static str) {
        self.show(glyph, text, None);
        self.0.glyph.add_css_class(tone);
        self.0.tone.set(Some(tone));
    }

    /// Springs the card up. The hide timer starts only once it is fully up: started on
    /// `show`, it could run out before a late first frame and the OSD never shows.
    fn reveal(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0.anim.animate_to_then(1.0, move || {
            if let Some(inner) = weak.upgrade() {
                Osd(inner).hide_later();
            }
        });
    }

    fn hide_later(&self) {
        let inner = &self.0;
        if let Some(pending) = inner.hide.take() {
            pending.remove();
        }
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(VISIBLE_FOR, move || {
            let Some(inner) = weak.upgrade() else { return };
            inner.hide.take();
            inner.shown.set(false);
            let weak = Rc::downgrade(&inner);
            inner.anim.animate_to_then(0.0, move || {
                if let Some(inner) = weak.upgrade()
                    && !inner.shown.get()
                {
                    inner.window.set_visible(false);
                }
            });
        });
        *inner.hide.borrow_mut() = Some(id);
    }
}
