//! The thin top bar, one per monitor. Hiding slides it up under the screen edge and
//! then unmaps it, which also releases its exclusive zone.

use std::cell::Cell;
use std::rc::Rc;

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features;
use crate::widgets::{Reveal, RevealBin};

struct Inner {
    window: gtk::Window,
    reveal: RevealBin,
    anim: Anim,
    shown: Cell<bool>,
}

#[derive(Clone)]
pub struct Bar(Rc<Inner>);

impl Bar {
    pub fn new(shell: &Shell, monitor: &gdk::Monitor) -> Self {
        let section = |class: &str| {
            gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .css_classes([class])
                .build()
        };
        let (left, center, right) = (section("bar-left"), section("bar-center"), section("bar-right"));
        features::populate_bar(shell, monitor, &left, &center, &right);
        let bar = gtk::CenterBox::builder()
            .css_classes(["bar"])
            .start_widget(&left)
            .center_widget(&center)
            .end_widget(&right)
            .build();
        features::bar_wheel(shell, monitor, &bar);
        let reveal = RevealBin::new(Reveal::Down, &bar);
        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-bar"])
            .child(&reveal)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some("yamato-bar"));
        window.set_layer(Layer::Top);
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(KeyboardMode::None);
        window.auto_exclusive_zone_enable();

        let bar = Bar(Rc::new(Inner {
            anim: Anim::new(&reveal, 1.0, Motion::Panel),
            window,
            reveal,
            shown: Cell::new(true),
        }));
        let weak = Rc::downgrade(&bar.0);
        bar.0.anim.connect_update(move |v| {
            if let Some(inner) = weak.upgrade() {
                inner.reveal.set_progress(v);
            }
        });
        let weak = Rc::downgrade(&bar.0);
        bar.0.reveal.connect_map(move |_| {
            if let Some(inner) = weak.upgrade()
                && inner.shown.get()
            {
                inner.anim.animate_to(1.0);
            }
        });
        // A resizable window grows with its content but never shrinks, so after a
        // switch to a lower style the bar kept the old height (and exclusive zone)
        // until a restart. Not resizable for one frame, it takes its natural height;
        // resizable again, it takes the full width the compositor gives it.
        let weak = Rc::downgrade(&bar.0);
        shell.style().connect_changed(move |_| {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            inner.window.set_resizable(false);
            let window = inner.window.clone();
            glib::idle_add_local_once(move || window.set_resizable(true));
            glib::ControlFlow::Continue
        });
        bar.0.window.present();
        bar
    }

    pub fn is_shown(&self) -> bool {
        self.0.shown.get()
    }

    pub fn set_shown(&self, show: bool) {
        let inner = &self.0;
        if inner.shown.replace(show) == show {
            return;
        }
        if show {
            if inner.window.is_visible() && inner.reveal.is_mapped() {
                inner.anim.animate_to(1.0);
            } else {
                inner.anim.jump(0.0);
                inner.window.present();
            }
        } else {
            let weak = Rc::downgrade(&self.0);
            inner.anim.animate_to_then(0.0, move || {
                if let Some(inner) = weak.upgrade()
                    && !inner.shown.get()
                {
                    inner.window.set_visible(false);
                }
            });
        }
    }

    pub fn destroy(&self) {
        self.0.window.destroy();
    }
}
