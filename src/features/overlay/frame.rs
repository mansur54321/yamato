//! One widget on the overlay canvas: a transparent 8 px resize margin around a
//! card with the title bar (centre, clickability, pin, close) and the content.

use gtk::prelude::*;

use crate::util;

/// The grab margin for resizing, set as the frame's CSS padding too.
pub const MARGIN: f64 = 8.0;

/// What a widget is and how its frame behaves.
pub struct Kind {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    /// Smallest content size when resizing.
    pub min: (i32, i32),
    pub resizable: bool,
    pub center_button: bool,
    /// Offers the "clickable while pinned" switch; without it the widget is always
    /// click-through when pinned.
    pub clickable: bool,
    /// Draws the card behind the content (the crosshair has none).
    pub card: bool,
}

pub struct Frame {
    pub kind: &'static Kind,
    pub outer: gtk::Box,
    pub content_box: gtk::Box,
    pub content: gtk::Widget,
    pub center: gtk::Button,
    pub click: gtk::Button,
    pub pin: gtk::Button,
    pub close: gtk::Button,
}

fn title_button(icon: &str, tip: &str) -> gtk::Button {
    gtk::Button::builder()
        .child(&util::icon(icon))
        .tooltip_text(tip)
        .focus_on_click(false)
        .css_classes(["icon-button", "overlay-title-button"])
        .build()
}

impl Frame {
    pub fn new(kind: &'static Kind, content: gtk::Widget) -> Self {
        let title = gtk::Box::builder().css_classes(["overlay-titlebar"]).build();
        title.append(&util::icon(kind.icon));
        title.append(
            &gtk::Label::builder()
                .label(crate::i18n::tr(kind.title))
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["overlay-title"])
                .build(),
        );
        let center = title_button("center_focus_strong", t!("Center"));
        center.set_visible(kind.center_button);
        let click = title_button("mouse", t!("Accept clicks when pinned"));
        let pin = title_button("keep", t!("Pin"));
        let close = title_button("close", t!("Close"));
        for b in [&center, &click, &pin, &close] {
            title.append(b);
        }
        let content_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["overlay-content"])
            .build();
        content.set_vexpand(true);
        content_box.append(&content);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["overlay-card"])
            .build();
        card.append(&title);
        card.append(&content_box);
        let outer = gtk::Box::builder().css_classes(["overlay-frame", kind.id]).build();
        if !kind.card {
            outer.add_css_class("bare");
        }
        outer.append(&card);
        Self { kind, outer, content_box, content, center, click, pin, close }
    }

    /// The content size, kept at least the declared and the content's own minimum.
    pub fn set_size(&self, width: f64, height: f64) -> (f64, f64) {
        if !self.kind.resizable || width <= 0.0 || height <= 0.0 {
            return (width, height);
        }
        let min_w = self.content.measure(gtk::Orientation::Horizontal, -1).0.max(self.kind.min.0);
        let w = width.round().max(min_w as f64);
        let min_h = self.content.measure(gtk::Orientation::Vertical, w as i32).0.max(self.kind.min.1);
        let h = height.round().max(min_h as f64);
        self.content_box.set_size_request(w as i32, h as i32);
        (w, h)
    }

    pub fn content_size(&self) -> (f64, f64) {
        (self.content_box.width() as f64, self.content_box.height() as f64)
    }
}

pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
