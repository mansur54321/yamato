//! Watched D-Bus objects: a `gio::DBusProxy` caches the properties and reports
//! every change, so a service reads them on demand instead of polling.

use gtk::{gio, glib, prelude::*};

const TIMEOUT_MS: i32 = 5_000;

/// gio's on-connection watcher unwraps a non-null bus in name-vanished.
/// GLib passes null if the connection itself closes. Remove lifetime watches
/// before that signal reaches them, including during session shutdown.
pub fn watch_service(
    bus: &gio::DBusConnection,
    name: &str,
    appeared: impl Fn(gio::DBusConnection, &str, &str) + 'static,
    vanished: impl Fn(gio::DBusConnection, &str) + 'static,
) {
    let watch = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = watch.clone();
    bus.connect_closed(move |_, _, _| {
        if let Some(id) = slot.lock().unwrap().take() {
            gio::bus_unwatch_name(id);
        }
    });
    let id = gio::bus_watch_name_on_connection(bus, name, gio::BusNameWatcherFlags::NONE, appeared, vanished);
    *watch.lock().unwrap() = Some(id);
}

/// Proxy for `iface` at `path`; `changed` runs once it is ready and after every
/// property change. Nothing runs when the service is missing.
pub fn watch(
    bus: gio::BusType,
    name: &str,
    path: &str,
    iface: &str,
    changed: impl Fn(&gio::DBusProxy) + 'static,
) {
    watch_with(bus, gio::DBusProxyFlags::DO_NOT_AUTO_START, name, path, iface, changed);
}

/// `watch` with the proxy flags chosen by the caller: without DO_NOT_AUTO_START a
/// bus-activated service that is not running yet is started.
pub fn watch_with(
    bus: gio::BusType,
    flags: gio::DBusProxyFlags,
    name: &str,
    path: &str,
    iface: &str,
    changed: impl Fn(&gio::DBusProxy) + 'static,
) {
    let what = format!("{name} {path}");
    gio::DBusProxy::for_bus(
        bus,
        flags,
        None,
        name,
        path,
        iface,
        gio::Cancellable::NONE,
        move |result| {
            let proxy = match result {
                Ok(proxy) => proxy,
                Err(e) => return log::debug!("{what}: {e}"),
            };
            // A missing service still yields a proxy, just without a name owner.
            if proxy.name_owner().is_none() {
                return log::debug!("{what}: not on the bus");
            }
            changed(&proxy);
            // The closure owns a reference: a proxy nobody else keeps is finalized as
            // soon as this callback returns, and its change signals stop for good.
            let keep = proxy.clone();
            proxy.connect_local("g-properties-changed", false, move |_| {
                changed(&keep);
                None
            });
        },
    );
}

pub fn f64_prop(proxy: &gio::DBusProxy, name: &str) -> f64 {
    proxy.cached_property(name).and_then(|v| v.get()).unwrap_or_default()
}

pub fn u32_prop(proxy: &gio::DBusProxy, name: &str) -> u32 {
    proxy.cached_property(name).and_then(|v| v.get()).unwrap_or_default()
}

pub fn i64_prop(proxy: &gio::DBusProxy, name: &str) -> i64 {
    proxy.cached_property(name).and_then(|v| v.get()).unwrap_or_default()
}

pub fn bool_prop(proxy: &gio::DBusProxy, name: &str) -> bool {
    proxy.cached_property(name).and_then(|v| v.get()).unwrap_or_default()
}

pub fn str_prop(proxy: &gio::DBusProxy, name: &str) -> String {
    proxy.cached_property(name).and_then(|v| v.get()).unwrap_or_default()
}

/// `org.freedesktop.DBus.Properties.Set` on the proxy's object.
pub fn set_prop(proxy: &gio::DBusProxy, name: &str, value: glib::Variant) {
    let conn = proxy.connection();
    let args = (proxy.interface_name().as_str(), name, value).to_variant();
    let what = format!("{} {name}", proxy.interface_name());
    conn.call(
        proxy.name().as_deref(),
        &proxy.object_path(),
        "org.freedesktop.DBus.Properties",
        "Set",
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        TIMEOUT_MS,
        gio::Cancellable::NONE,
        move |result| {
            if let Err(e) = result {
                log::warn!("{what}: {e}");
            }
        },
    );
}

/// A method call on the system bus whose reply is only logged when it fails.
pub fn call_system(name: &str, path: &str, iface: &str, method: &str, args: glib::Variant) {
    let what = format!("{iface}.{method}");
    let (name, path, iface, method) = (name.to_owned(), path.to_owned(), iface.to_owned(), method.to_owned());
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
        let bus = match bus {
            Ok(bus) => bus,
            Err(e) => return log::warn!("{what}: {e}"),
        };
        bus.call(
            Some(&name),
            &path,
            &iface,
            &method,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(e) = result {
                    log::warn!("{what}: {e}");
                }
            },
        );
    });
}

/// Reads one property of an object on the system bus; `done` runs only on success.
pub fn get_system(name: &str, path: &str, iface: &str, prop: &str, done: impl FnOnce(glib::Variant) + 'static) {
    let what = format!("{iface}.{prop}");
    let (name, path, args) = (name.to_owned(), path.to_owned(), (iface, prop).to_variant());
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
        let bus = match bus {
            Ok(bus) => bus,
            Err(e) => return log::warn!("{what}: {e}"),
        };
        bus.call(
            Some(&name),
            &path,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| match result {
                // The reply is (v,).
                Ok(reply) => done(reply.child_value(0).as_variant().unwrap_or(reply)),
                Err(e) => log::warn!("{what}: {e}"),
            },
        );
    });
}
