//! Wi-Fi signal strength as four rising bars drawn in the widget's CSS colour.

use std::cell::Cell;

use gtk::{gdk, glib, graphene, prelude::*, subclass::prelude::*};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SignalBars {
        pub level: Cell<u8>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SignalBars {
        const NAME: &'static str = "YamatoSignalBars";
        type Type = super::SignalBars;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("signalbars");
        }
    }

    impl ObjectImpl for SignalBars {}

    impl WidgetImpl for SignalBars {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w < 4.0 || h < 4.0 {
                return;
            }
            let color = obj.color();
            let unlit = gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * 0.25);
            let bar = ((w - 3.0) / 4.0).floor().max(1.0);
            let level = self.level.get();
            for i in 0..4u8 {
                let height = (h * f32::from(i + 1) / 4.0).round();
                let rect = graphene::Rect::new(f32::from(i) * (bar + 1.0), h - height, bar, height);
                snapshot.append_color(if i < level { &color } else { &unlit }, &rect);
            }
        }
    }
}

glib::wrapper! {
    /// Size comes from CSS `min-width` / `min-height`, colour from CSS `color`.
    pub struct SignalBars(ObjectSubclass<imp::SignalBars>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SignalBars {
    pub fn new() -> Self {
        glib::Object::builder().property("valign", gtk::Align::Center).build()
    }

    pub fn set_strength(&self, strength: u8) {
        let level = level(strength);
        if self.imp().level.replace(level) != level {
            self.queue_draw();
        }
    }
}

/// Lit bars (0..=4) for a strength in percent.
pub fn level(strength: u8) -> u8 {
    match strength {
        80.. => 4,
        55.. => 3,
        30.. => 2,
        5.. => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn levels() {
        let got: Vec<u8> = [0, 4, 5, 29, 30, 54, 55, 79, 80, 100].into_iter().map(super::level).collect();
        assert_eq!(got, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4]);
    }
}
