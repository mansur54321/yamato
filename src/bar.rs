//! Each monitor has a bar and, for some layouts, a desktop clock and player.
//! Hiding it releases its exclusive zone once it slides off the edge.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features;
use crate::style::Layout;
use crate::widgets::{Reveal, RevealBin};

struct Inner {
    window: gtk::Window,
    desktop: Option<gtk::Window>,
    desk_fade: Option<Anim>,
    reveal: RevealBin,
    anim: Anim,
    shown: Cell<bool>,
    release: RefCell<Option<glib::SourceId>>,
}

#[derive(Clone)]
pub struct Bar(Rc<Inner>);

impl Bar {
    fn horizontal(shell: &Shell, monitor: &gdk::Monitor, ii: bool) -> gtk::Widget {
        let section = |class: &str| {
            gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .css_classes([class])
                .build()
        };
        let (left, center, right) = (section("bar-left"), section("bar-center"), section("bar-right"));
        if ii {
            features::ii_bar::populate(shell, monitor, &left, &center, &right);
        } else {
            features::populate_bar(shell, monitor, &left, &center, &right);
        }
        let bar = gtk::CenterBox::builder()
            .css_classes(["bar"])
            .hexpand(true)
            .start_widget(&left)
            .center_widget(&center)
            .end_widget(&right)
            .build();
        if !ii { features::bar_wheel(shell, monitor, &bar); }
        bar.upcast()
    }

    pub fn content(shell: &Shell, monitor: &gdk::Monitor, layout: Layout) -> gtk::Widget {
        if layout == Layout::Rail { return features::rail::build(shell, monitor); }
        let build = move |s: &Shell, m: &gdk::Monitor| {
            if layout == Layout::Split { features::miku::groups(s, m).upcast() }
            else { Self::horizontal(s, m, layout == Layout::Ii) }
        };
        let band = |width| [850, 900, 1000, 1050, 1120, 1280, 1440, 1560, 1700, 1880, 2050, 2300]
            .partition_point(|&n| n <= width);
        let previous = Cell::new(band(monitor.geometry().width()));
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        if layout == Layout::Split { holder.add_css_class("mi-strip"); }
        holder.append(&build(shell, monitor));
        let (weak, s) = (holder.downgrade(), shell.clone());
        let id = monitor.connect_geometry_notify(move |m| {
            let next = band(m.geometry().width());
            if previous.replace(next) != next && let Some(root) = weak.upgrade() {
                if let Some(old) = root.first_child() { root.remove(&old); }
                root.append(&build(&s, m));
            }
        });
        let (m, signal) = (monitor.clone(), RefCell::new(Some(id)));
        holder.connect_destroy(move |_| {
            if let Some(id) = signal.take() { m.disconnect(id); }
        });
        holder.upcast()
    }

    pub fn new(shell: &Shell, monitor: &gdk::Monitor, shown: bool) -> Self {
        let layout = shell.style().meta().layout();
        let rail = layout == Layout::Rail;
        let child = Self::content(shell, monitor, layout);
        let (motion, edge) = if rail {
            (Reveal::Left, Edge::Bottom)
        } else {
            (Reveal::Down, Edge::Right)
        };
        let reveal = RevealBin::new(motion, &child);
        if layout.has_desktop() { reveal.set_progress(0.0); }
        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-bar"])
            .child(&reveal)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some(if rail { "yamato-rail" } else { "yamato-bar" }));
        window.set_layer(Layer::Top);
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Left, edge] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(KeyboardMode::None);
        window.auto_exclusive_zone_enable();

        let desktop = shell.style().meta().show_desktop().then(|| features::rail::desktop(shell, monitor, layout));
        let desk_fade = desktop.as_ref().map(|window| {
            let fade = Anim::new(window, 1.0, Motion::Panel);
            let child = window.child().unwrap();
            fade.connect_update(move |v| {
                if let Some(reveal) = child.downcast_ref::<RevealBin>() { reveal.set_progress(v); }
                else { child.set_opacity(v.clamp(0.0, 1.0)); }
            });
            fade
        });
        let bar = Bar(Rc::new(Inner {
            anim: Anim::new(&reveal, reveal.progress(), Motion::Panel),
            desktop,
            desk_fade,
            window,
            reveal,
            shown: Cell::new(shown),
            release: RefCell::new(None),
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
            Bar(inner).fit();
            glib::ControlFlow::Continue
        });
        if shown {
            bar.0.window.present();
            if let Some(desk) = &bar.0.desktop { desk.present(); }
        }
        bar
    }

    pub fn is_shown(&self) -> bool {
        self.0.shown.get()
    }

    fn fit(&self) {
        let window = self.0.window.clone();
        window.set_resizable(false);
        let weak = window.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak.upgrade() {
                window.set_resizable(true);
                window.auto_exclusive_zone_enable();
            }
        });
    }

    /// Keep application windows still while other bar sizes are previewed.
    pub fn pin_zone(&self, pin: bool) {
        let window = &self.0.window;
        if pin {
            let vertical = window.is_anchor(Edge::Bottom);
            window.set_exclusive_zone(if vertical { window.width() } else { window.height() });
        } else {
            self.fit();
        }
    }

    pub fn set_shown(&self, show: bool) {
        let inner = &self.0;
        if inner.shown.replace(show) == show {
            return;
        }
        if show {
            if let Some(id) = inner.release.take() {
                id.remove();
            }
            // A hover animation can leave a hidden surface's last frame in
            // PREPARING. Keep the widgets, but remap with a fresh frame clock.
            for window in std::iter::once(&inner.window).chain(inner.desktop.iter()) {
                if !window.is_visible() && window.is_realized() {
                    WidgetExt::unrealize(window);
                }
            }
            if let Some(desk) = &inner.desktop { desk.set_visible(true); }
        }
        if let Some(fade) = &inner.desk_fade { fade.animate_to(if show { 1. } else { 0. }); }
        if let Some(desk) = &inner.desktop { desk.set_can_target(show); }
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
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade()
                        && !inner.shown.get() && !inner.anim.is_running()
                    {
                        inner.window.set_visible(false);
                        if let Some(desk) = &inner.desktop { desk.set_visible(false); }
                        let weak = Rc::downgrade(&inner);
                        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(550), move || {
                            if let Some(inner) = weak.upgrade() {
                                inner.release.take();
                                if !inner.shown.get() && !inner.window.is_visible() {
                                    WidgetExt::unrealize(&inner.window);
                                    if let Some(desk) = &inner.desktop && !desk.is_visible() {
                                        WidgetExt::unrealize(desk);
                                    }
                                    crate::util::trim_heap();
                                }
                            }
                        });
                        if let Some(old) = inner.release.replace(Some(id)) {
                            old.remove();
                        }
                    }
                });
            });
        }
    }

    pub fn destroy(&self) {
        if let Some(desk) = &self.0.desktop { desk.destroy(); }
        self.0.window.destroy();
    }
}
