//! org.kde.StatusNotifierWatcher, served when yamato may own session bus names.
//! Apps register their items here and hosts follow the list; entries are dropped
//! when their bus name leaves the bus.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use super::host::{WATCHER, WATCHER_PATH};
use super::item::{TIMEOUT_MS, parse_address};

const INTERFACE: &str = r#"<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem"><arg name="service" type="s" direction="in"/></method>
    <method name="RegisterStatusNotifierHost"><arg name="service" type="s" direction="in"/></method>
    <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
    <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
    <property name="ProtocolVersion" type="i" access="read"/>
    <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
    <signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
    <signal name="StatusNotifierHostRegistered"/>
    <signal name="StatusNotifierHostUnregistered"/>
  </interface>
</node>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Item,
    Host,
}

struct Entry {
    id: String,
    /// Ends the watch on the entry's bus name.
    unwatch: Box<dyn FnOnce()>,
}

struct Watcher {
    bus: gio::DBusConnection,
    items: RefCell<Vec<Entry>>,
    hosts: RefCell<Vec<Entry>>,
}

/// Serves the watcher object and asks for the name, replacing another watcher.
/// The object registration owns the watcher for the life of the connection.
pub fn start(bus: &gio::DBusConnection) {
    let info = match gio::DBusNodeInfo::for_xml(INTERFACE) {
        Ok(node) => node.lookup_interface(WATCHER),
        Err(e) => {
            log::warn!("tray: watcher interface: {e}");
            return;
        }
    };
    let Some(info) = info else {
        return;
    };
    let watcher = Rc::new(Watcher { bus: bus.clone(), items: RefCell::default(), hosts: RefCell::default() });
    let (calls, props) = (watcher.clone(), watcher.clone());
    let registered = bus
        .register_object(WATCHER_PATH, &info)
        .method_call(move |_, sender, _, _, method, args, invocation| {
            let arg = args.try_child_value(0);
            let arg = arg.as_ref().and_then(|a| a.str()).unwrap_or_default();
            let sender = sender.unwrap_or_default();
            let result = match method {
                "RegisterStatusNotifierItem" => calls.register_item(sender, arg),
                "RegisterStatusNotifierHost" => calls.register_host(sender, arg),
                _ => Err(format!("no method {method}")),
            };
            match result {
                Ok(()) => invocation.return_value(None),
                Err(e) => invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", &e),
            }
        })
        .property(move |_, _, _, _, name| props.property(name))
        .build();
    if let Err(e) = registered {
        log::warn!("tray: cannot serve the StatusNotifierWatcher: {e}");
        return;
    }
    gio::bus_own_name_on_connection(
        bus,
        WATCHER,
        gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE,
        |_, _| log::info!("tray: serving the StatusNotifierWatcher"),
        move |_, _| {
            // Apps register again with whoever took the name; yamato follows it as a host.
            log::info!("tray: the StatusNotifierWatcher is served elsewhere");
            watcher.clear();
        },
    );
}

impl Watcher {
    fn register_item(self: &Rc<Self>, sender: &str, arg: &str) -> Result<(), String> {
        // Items pass their bus name, or only an object path on the calling connection.
        let address = if arg.starts_with('/') { format!("{sender}{arg}") } else { arg.to_owned() };
        let (service, path) = parse_address(&address).ok_or_else(|| format!("not an item: {arg:?}"))?;
        let id = format!("{service}{path}");
        if self.items.borrow().iter().any(|e| e.id == id) {
            return Ok(());
        }
        // A name already gone would be announced and withdrawn at once.
        let weak = Rc::downgrade(self);
        self.bus.call(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(service.as_str(),).to_variant()),
            glib::VariantTy::new("(b)").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(watcher) = weak.upgrade() else {
                    return;
                };
                match reply.map(|reply| reply.child_value(0).get::<bool>()) {
                    Ok(Some(false)) => log::debug!("tray: {id} is not on the bus, not registering it"),
                    Ok(_) => watcher.add_item(&service, id),
                    // Taken on trust: the watch drops it if the name is gone.
                    Err(e) => {
                        log::warn!("tray: NameHasOwner {service}: {e}");
                        watcher.add_item(&service, id);
                    }
                }
            },
        );
        Ok(())
    }

    /// Lists an item whose name is on the bus; it may have come twice meanwhile.
    fn add_item(self: &Rc<Self>, service: &str, id: String) {
        if self.items.borrow().iter().any(|e| e.id == id) {
            return;
        }
        let unwatch = self.watch(service, Kind::Item, &id);
        self.items.borrow_mut().push(Entry { id: id.clone(), unwatch });
        self.emit("StatusNotifierItemRegistered", Some(&(id.as_str(),).to_variant()));
    }

    fn register_host(self: &Rc<Self>, sender: &str, arg: &str) -> Result<(), String> {
        let name = if gio::dbus_is_name(arg) { arg } else { sender };
        if name.is_empty() {
            return Err(format!("not a host: {arg:?}"));
        }
        if self.hosts.borrow().iter().any(|e| e.id == name) {
            return Ok(());
        }
        let unwatch = self.watch(name, Kind::Host, name);
        self.hosts.borrow_mut().push(Entry { id: name.to_owned(), unwatch });
        self.emit("StatusNotifierHostRegistered", None);
        Ok(())
    }

    fn list(&self, kind: Kind) -> &RefCell<Vec<Entry>> {
        match kind {
            Kind::Item => &self.items,
            Kind::Host => &self.hosts,
        }
    }

    /// Drops the entry when `name` leaves the bus (or is not on it at all).
    fn watch(self: &Rc<Self>, name: &str, kind: Kind, id: &str) -> Box<dyn FnOnce()> {
        let (weak, id) = (Rc::downgrade(self), id.to_owned());
        let watch = gio::bus_watch_name_on_connection(
            &self.bus,
            name,
            gio::BusNameWatcherFlags::NONE,
            |_, _, _| (),
            move |_, _| {
                if let Some(watcher) = weak.upgrade() {
                    watcher.vanished(kind, &id);
                }
            },
        );
        Box::new(move || gio::bus_unwatch_name(watch))
    }

    fn vanished(&self, kind: Kind, id: &str) {
        let entry = {
            let mut list = self.list(kind).borrow_mut();
            list.iter().position(|e| e.id == id).map(|i| list.remove(i))
        };
        let Some(entry) = entry else {
            return;
        };
        // Not from inside the watch's own callback.
        glib::idle_add_local_once(entry.unwatch);
        match kind {
            Kind::Item => self.emit("StatusNotifierItemUnregistered", Some(&(id,).to_variant())),
            Kind::Host => self.emit("StatusNotifierHostUnregistered", None),
        }
    }

    fn clear(&self) {
        for entry in self.items.take().into_iter().chain(self.hosts.take()) {
            (entry.unwatch)();
        }
    }

    fn property(&self, name: &str) -> glib::Variant {
        match name {
            "RegisteredStatusNotifierItems" => {
                self.items.borrow().iter().map(|e| e.id.clone()).collect::<Vec<_>>().to_variant()
            }
            "IsStatusNotifierHostRegistered" => (!self.hosts.borrow().is_empty()).to_variant(),
            _ => 0i32.to_variant(),
        }
    }

    fn emit(&self, signal: &str, args: Option<&glib::Variant>) {
        if let Err(e) = self.bus.emit_signal(None, WATCHER_PATH, WATCHER, signal, args) {
            log::debug!("tray: {signal}: {e}");
        }
    }
}
