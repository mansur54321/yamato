//! Status notifier tray: a row of 16 px item icons with their menus. yamato serves
//! the StatusNotifierWatcher itself when it may own session names and is a host on
//! whichever watcher runs otherwise.

mod host;
mod item;
mod menu;
mod watcher;

use std::path::Path;
use std::rc::Rc;

use gtk::{gdk, gio, glib, graphene, prelude::*};

use crate::app::Shell;
use crate::util;
use host::Tray;
use item::{Item, Props, Status};

const ICON_SIZE: i32 = 16;

/// In the nested test session on the host bus the items belong to the user's real
/// apps: they may be read, never poked.
fn read_only() -> bool {
    util::is_test() && !util::may_own_bus_names()
}

/// Every call that makes an app do something goes through here (reads do not).
/// In the read-only session it is refused, and `done` gets the refusal.
fn act(
    bus: &gio::DBusConnection,
    service: &str,
    path: &str,
    interface: &str,
    method: &str,
    args: glib::Variant,
    done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
) {
    if read_only() {
        log::info!("tray: test session on the host bus, not calling {method} on {service}{path}");
        return done(Err(glib::Error::new(gio::IOErrorEnum::PermissionDenied, "read-only test session")));
    }
    bus.call(
        Some(service),
        path,
        interface,
        method,
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        item::TIMEOUT_MS,
        gio::Cancellable::NONE,
        done,
    );
}

pub fn init(shell: &Shell) {
    shell.provide(Tray::new());
    shell.register_command("tray", "list the tray items (read-only)", |shell, args| {
        if !args.is_empty() {
            return Err("tray is read-only".into());
        }
        let tray = shell.get::<Tray>().ok_or("tray service is missing")?;
        Ok(report(&tray))
    });
}

pub fn tray(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(tray) = shell.get::<Tray>() else {
        return util::placeholder("tray");
    };
    let row = gtk::Box::builder().css_classes(["module", "tray"]).visible(false).build();
    let weak = row.downgrade();
    let monitor = monitor.clone();
    tray.subscribe(move |items| {
        let Some(row) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        sync(&row, items, &monitor);
        glib::ControlFlow::Continue
    });
    row.upcast()
}

/// Brings the row's children (named by item address) in line with the item list.
fn sync(row: &gtk::Box, items: &[Rc<Item>], monitor: &gdk::Monitor) {
    let existing = children(row);
    for child in &existing {
        if !items.iter().any(|item| item.address == child.widget_name()) {
            row.remove(child);
        }
    }
    let mut previous: Option<gtk::Widget> = None;
    for item in items {
        let child = match existing.iter().find(|c| c.widget_name() == item.address) {
            Some(child) => child.clone(),
            None => {
                let child = item_widget(item, row, monitor);
                row.append(&child);
                child
            }
        };
        row.reorder_child_after(&child, previous.as_ref());
        previous = Some(child);
    }
    update_row(row);
}

fn children(widget: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    std::iter::successors(widget.first_child(), |c| c.next_sibling()).collect()
}

/// `get_visible`: `is_visible` also checks the ancestors, and the row starts hidden.
fn update_row(row: &gtk::Box) {
    row.set_visible(children(row).iter().any(|c| c.get_visible()));
}

fn item_widget(item: &Rc<Item>, row: &gtk::Box, monitor: &gdk::Monitor) -> gtk::Widget {
    let image = gtk::Image::builder().pixel_size(ICON_SIZE).build();
    let widget = gtk::Box::builder()
        .name(item.address.as_str())
        .css_classes(["tray-item"])
        .visible(false)
        .build();
    widget.append(&image);

    let click = gtk::GestureClick::builder().button(0).build();
    let (target, monitor) = (item.clone(), monitor.clone());
    click.connect_released(move |gesture, _, x, y| {
        let Some(anchor) = gesture.widget() else {
            return;
        };
        let (x, y) = screen_point(&anchor, x, y, &monitor);
        match gesture.current_button() {
            gdk::BUTTON_PRIMARY => primary(&target, &anchor, x, y),
            gdk::BUTTON_MIDDLE => target.secondary_activate(x, y),
            gdk::BUTTON_SECONDARY => {
                if let Some(props) = target.props() {
                    menu_or_context(&target, &props, &anchor, x, y);
                }
            }
            _ => {}
        }
    });
    widget.add_controller(click);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let carry = std::cell::Cell::new(0.0);
    let target = item.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let (delta, rest) = crate::features::workspaces::notches(carry.get(), dy);
        carry.set(rest);
        if delta != 0 {
            target.scroll(delta);
        }
        glib::Propagation::Stop
    });
    widget.add_controller(scroll);

    let refs = (row.downgrade(), widget.downgrade(), image.downgrade(), Rc::downgrade(item));
    item.subscribe(move |props| {
        let (Some(row), Some(widget), Some(image), Some(item)) =
            (refs.0.upgrade(), refs.1.upgrade(), refs.2.upgrade(), refs.3.upgrade())
        else {
            return glib::ControlFlow::Break;
        };
        set_icon(&image, &item, props);
        let tooltip = props.tooltip();
        widget.set_tooltip_text(Some(tooltip.as_str()).filter(|t| !t.is_empty()));
        if props.status == Status::NeedsAttention {
            widget.add_css_class("urgent");
        } else {
            widget.remove_css_class("urgent");
        }
        widget.set_visible(props.status != Status::Passive);
        update_row(&row);
        glib::ControlFlow::Continue
    });
    let target = item.clone();
    image.connect_scale_factor_notify(move |image| {
        if let Some(props) = target.props() {
            set_icon(image, &target, &props);
        }
    });
    widget.upcast()
}

/// SNI wants screen coordinates: the point in the bar window plus the monitor origin.
fn screen_point(widget: &gtk::Widget, x: f64, y: f64, monitor: &gdk::Monitor) -> (i32, i32) {
    let origin = monitor.geometry();
    let point = graphene::Point::new(x as f32, y as f32);
    let point = widget
        .root()
        .and_then(|root| widget.compute_point(&root, &point))
        .unwrap_or(point);
    (origin.x() + point.x() as i32, origin.y() + point.y() as i32)
}

/// Left click: `Activate`, or the menu for items that are only a menu (and for
/// items that do not implement `Activate`).
fn primary(item: &Rc<Item>, anchor: &gtk::Widget, x: i32, y: i32) {
    let Some(props) = item.props() else {
        return;
    };
    if props.item_is_menu {
        return menu_or_context(item, &props, anchor, x, y);
    }
    let (fallback, anchor) = (item.clone(), anchor.downgrade());
    item.activate(x, y, move || {
        if let Some(anchor) = anchor.upgrade()
            && let Some(props) = fallback.props()
            && let Some(menu) = &props.menu
        {
            menu::open(&fallback, menu, &anchor);
        }
    });
}

fn menu_or_context(item: &Rc<Item>, props: &Props, anchor: &gtk::Widget, x: i32, y: i32) {
    match &props.menu {
        Some(menu) => menu::open(item, menu, anchor),
        None => item.context_menu(x, y),
    }
}

/// Icon name first (a file path, an icon from the item's own theme path, then from
/// the user's theme), then the pixmaps at the bar's scale.
fn set_icon(image: &gtk::Image, item: &Item, props: &Props) {
    let (name, pixmaps) = props.icon();
    if name.starts_with('/') && Path::new(name).is_file() {
        // As a GIcon it is loaded at the size and scale drawn.
        image.set_from_gicon(&gio::FileIcon::new(&gio::File::for_path(name)));
        return;
    }
    if !name.is_empty() {
        if let Some(theme) = item.icon_theme(&props.icon_theme_path)
            && theme.has_icon(name)
        {
            let (scale, direction) = (image.scale_factor(), image.direction());
            let icon = theme.lookup_icon(name, &[], ICON_SIZE, scale, direction, gtk::IconLookupFlags::empty());
            image.set_paintable(Some(&icon));
            return;
        }
        if gtk::IconTheme::for_display(&image.display()).has_icon(name) {
            image.set_icon_name(Some(name));
            return;
        }
    }
    if let Some(texture) = pixmaps.texture(ICON_SIZE * image.scale_factor()) {
        image.set_paintable(Some(&texture));
    } else {
        image.set_icon_name(Some(if name.is_empty() { "image-missing" } else { name }));
    }
}

fn report(tray: &Tray) -> String {
    let items = tray.items();
    let mut lines = vec![
        format!("watcher: {}", tray.watcher_role()),
        format!("host: {}", tray.host_name()),
        format!("items: {}", items.len()),
    ];
    if read_only() {
        lines.push("mode: read-only (test session on the host bus)".into());
    }
    for item in &items {
        let Some(props) = item.props() else {
            lines.push(format!("- {} (not loaded)", item.address));
            continue;
        };
        let status = match props.status {
            Status::Passive => "passive",
            Status::Active => "active",
            Status::NeedsAttention => "needs attention",
        };
        let (name, pixmaps) = props.icon();
        let sizes: Vec<String> = pixmaps.list.iter().map(|p| format!("{}x{}", p.width, p.height)).collect();
        let mut icon = Vec::new();
        if !name.is_empty() {
            icon.push(format!("icon {name}"));
        }
        if !sizes.is_empty() {
            icon.push(format!("pixmaps {}", sizes.join(" ")));
        }
        let icon = if icon.is_empty() { "no icon".into() } else { icon.join(", ") };
        let menu = match (&props.menu, props.item_is_menu) {
            (Some(_), true) => "menu only",
            (Some(_), false) => "menu",
            (None, true) => "context menu only",
            (None, false) => "no menu",
        };
        lines.push(format!("- {}: {status}, {icon}, {menu} ({})", props.id, item.address));
    }
    lines.join("\n")
}
