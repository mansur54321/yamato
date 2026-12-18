//! ii's bottom widget group, down to the timer: the calendar and the to-do list
//! live in the agenda panel under the clock. Collapsed, it is one line with the
//! date. The collapsed state is remembered.

use std::rc::Rc;

use chrono::Local;
use gtk::prelude::*;

use super::{Store, timer};
use crate::features::power::set_class;
use crate::util;

pub struct Bottom {
    root: gtk::Box,
    revealer: gtk::Revealer,
    collapsed: gtk::Box,
    summary: gtk::Label,
}

impl Bottom {
    pub fn new(store: &Rc<Store>, timers: &Rc<timer::Timers>) -> Rc<Self> {
        let summary = gtk::Label::builder().css_classes(["sbr-bottom-summary"]).xalign(0.0).hexpand(true).build();
        let collapse = gtk::Button::builder()
            .child(&util::icon("keyboard_arrow_down"))
            .css_classes(["sbr-rail-collapse"])
            .valign(gtk::Align::Start)
            .tooltip_text(t!("Collapse"))
            .build();
        let page = timer::view(timers);
        page.set_hexpand(true);
        let expanded = gtk::Box::builder().spacing(10).css_classes(["sbr-expanded"]).vexpand(false).build();
        expanded.append(&collapse);
        expanded.append(&page);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(180)
            .child(&expanded)
            .build();

        let expand = gtk::Button::builder()
            .child(&util::icon("keyboard_arrow_up"))
            .css_classes(["sbr-rail-collapse"])
            .tooltip_text(t!("Expand"))
            .build();
        let collapsed = gtk::Box::builder().spacing(10).css_classes(["sbr-bottom-collapsed"]).build();
        collapsed.append(&expand);
        collapsed.append(&summary);

        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sbr-bottom"]).vexpand(false).build();
        root.append(&revealer);
        root.append(&collapsed);

        let bottom = Rc::new(Bottom { root, revealer, collapsed, summary });
        bottom.set_collapsed(store.0.borrow().collapsed);
        for (button, collapsed) in [(&collapse, true), (&expand, false)] {
            let (weak, store) = (Rc::downgrade(&bottom), store.clone());
            button.connect_clicked(move |_| {
                if let Some(b) = weak.upgrade() {
                    b.set_collapsed(collapsed);
                    store.update(|s| s.collapsed = collapsed);
                }
            });
        }
        bottom
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn opened(&self) {
        let date = Local::now().date_naive();
        use crate::features::agenda::dates;
        self.summary.set_label(&format!("{}, {}", dates::weekday(date), dates::long_date(date)));
    }

    fn set_collapsed(&self, collapsed: bool) {
        self.revealer.set_reveal_child(!collapsed);
        self.collapsed.set_visible(collapsed);
        set_class(&self.root, "collapsed", collapsed);
    }
}
