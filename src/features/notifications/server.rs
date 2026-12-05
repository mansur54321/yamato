//! `org.freedesktop.Notifications` (spec 1.2) on the session bus: parses calls into
//! requests for the store; the store emits the signals.

use std::collections::HashMap;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use super::icon::Source;
use super::markup;
use super::service::{Body, Notifications, Reason, Request, Urgency};
use crate::util;

pub const PATH: &str = "/org/freedesktop/Notifications";
pub const INTERFACE: &str = "org.freedesktop.Notifications";

/// Only what is really implemented: links in bodies are clickable, the history
/// keeps notifications after their popup, synchronous tags replace in place.
const CAPABILITIES: [&str; 8] = [
    "actions",
    "body",
    "body-hyperlinks",
    "body-markup",
    "icon-static",
    "inline-reply",
    "persistence",
    "x-canonical-private-synchronous",
];
const MAX_ACTIONS: usize = 8;

const XML: &str = r#"<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities">
      <arg direction="out" type="as" name="capabilities"/>
    </method>
    <method name="Notify">
      <arg direction="in" type="s" name="app_name"/>
      <arg direction="in" type="u" name="replaces_id"/>
      <arg direction="in" type="s" name="app_icon"/>
      <arg direction="in" type="s" name="summary"/>
      <arg direction="in" type="s" name="body"/>
      <arg direction="in" type="as" name="actions"/>
      <arg direction="in" type="a{sv}" name="hints"/>
      <arg direction="in" type="i" name="expire_timeout"/>
      <arg direction="out" type="u" name="id"/>
    </method>
    <method name="CloseNotification">
      <arg direction="in" type="u" name="id"/>
    </method>
    <method name="GetServerInformation">
      <arg direction="out" type="s" name="name"/>
      <arg direction="out" type="s" name="vendor"/>
      <arg direction="out" type="s" name="version"/>
      <arg direction="out" type="s" name="spec_version"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u" name="id"/>
      <arg type="u" name="reason"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u" name="id"/>
      <arg type="s" name="action_key"/>
    </signal>
    <signal name="NotificationReplied">
      <arg type="u" name="id"/>
      <arg type="s" name="text"/>
    </signal>
  </interface>
</node>"#;

type NotifyArgs = (String, u32, String, String, String, Vec<String>, HashMap<String, glib::Variant>, i32);

/// Takes the name over from whoever holds it and lets the next server take it
/// back. Without the name the store only keeps history.
pub fn start(service: &Rc<Notifications>) {
    if !util::may_own_bus_names() {
        log::info!("test mode without the private bus: not serving notifications");
        return;
    }
    let (bus, acquired, lost) = (service.clone(), service.clone(), service.clone());
    gio::bus_own_name(
        gio::BusType::Session,
        INTERFACE,
        gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE,
        move |conn, _| register(&bus, &conn),
        move |_, _| {
            acquired.set_owned(true);
            log::info!("serving {INTERFACE}");
        },
        move |conn, _| {
            lost.set_owned(false);
            match conn {
                Some(_) => log::warn!("lost {INTERFACE} to another server; popups stop, history stays"),
                None => log::warn!("no session bus; notifications are not served"),
            }
        },
    );
}

fn register(service: &Rc<Notifications>, conn: &gio::DBusConnection) {
    let Some(info) = interface_info() else {
        log::warn!("notification interface XML does not parse");
        return;
    };
    let handler = service.clone();
    let registered = conn
        .register_object(PATH, &info)
        .method_call(move |_, _, _, _, method, params, inv| call(&handler, method, &params, inv))
        .build();
    match registered {
        Ok(_) => service.set_connection(conn.clone()),
        Err(e) => log::warn!("cannot export {PATH}: {e}"),
    }
}

fn interface_info() -> Option<gio::DBusInterfaceInfo> {
    gio::DBusNodeInfo::for_xml(XML).ok()?.lookup_interface(INTERFACE)
}

fn call(service: &Rc<Notifications>, method: &str, params: &glib::Variant, inv: gio::DBusMethodInvocation) {
    match method {
        "Notify" => match params.get::<NotifyArgs>() {
            Some(args) => service.notify(request(args), move |id| inv.return_value(Some(&(id,).to_variant()))),
            None => inv.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "malformed Notify call"),
        },
        "CloseNotification" => {
            inv.return_value(None);
            // Unknown ids are not an error: mako, dunst and GNOME accept them too,
            // and libnotify clients would only log the error.
            if let Some((id,)) = params.get::<(u32,)>() {
                service.close(id, Reason::Closed);
            }
        }
        "GetCapabilities" => {
            let caps: Vec<String> = CAPABILITIES.iter().map(|c| (*c).to_owned()).collect();
            inv.return_value(Some(&(caps,).to_variant()));
        }
        "GetServerInformation" => {
            let info = ("yamato", "yamato", env!("CARGO_PKG_VERSION"), "1.2");
            inv.return_value(Some(&info.to_variant()));
        }
        _ => inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", &format!("no method {method}")),
    }
}

fn request(args: NotifyArgs) -> Request {
    let (app_name, replaces_id, app_icon, summary, body, actions, hints, timeout) = args;
    let hint = |keys: &[&str]| keys.iter().find_map(|key| hints.get(*key));
    let text = |keys: &[&str]| hint(keys).and_then(|v| v.str().map(str::to_owned));
    let entry = text(&["desktop-entry"]).unwrap_or_default();
    let mut app_name = markup::clean(app_name.trim(), 256);
    if app_name.is_empty() {
        app_name = markup::clean(&entry, 256);
    }

    let mut icons = Vec::new();
    icons.extend(hint(&["image-data", "image_data"]).and_then(Source::raw));
    icons.extend(text(&["image-path", "image_path"]).and_then(|p| Source::path_or_name(&p)));
    icons.extend(Source::path_or_name(&app_icon));
    icons.extend(hint(&["icon_data"]).and_then(Source::raw));
    icons.extend(Source::desktop_entry(&entry));

    Request {
        app_name,
        replaces_id,
        summary: markup::clean(&summary, 1024),
        body: Body::from_client(&body),
        actions: actions
            .as_chunks::<2>()
            .0
            .iter()
            .take(MAX_ACTIONS)
            .map(|[key, label]| {
                let label = markup::clean(label.trim(), 64);
                let label = if label.is_empty() { markup::clean(key, 64) } else { label };
                (key.clone(), label)
            })
            .collect(),
        urgency: match hint(&["urgency"]).and_then(int) {
            Some(0) => Urgency::Low,
            Some(2) => Urgency::Critical,
            _ => Urgency::Normal,
        },
        category: text(&["category"]).map(|c| markup::clean(&c, 64)).unwrap_or_default(),
        value: hint(&["value"]).and_then(int).map(|v| v.clamp(0, 100) as i32),
        transient: hint(&["transient"]).is_some_and(flag),
        resident: hint(&["resident"]).is_some_and(flag),
        sync_tag: text(&["x-canonical-private-synchronous", "synchronous"])
            .filter(|tag| !tag.is_empty())
            .map(|tag| markup::clean(&tag, 256)),
        timeout,
        icons,
    }
}

/// Integer hints arrive in whatever width the client picked.
fn int(v: &glib::Variant) -> Option<i64> {
    match v.type_().as_str() {
        "y" => v.get::<u8>().map(i64::from),
        "n" => v.get::<i16>().map(i64::from),
        "q" => v.get::<u16>().map(i64::from),
        "i" => v.get::<i32>().map(i64::from),
        "u" => v.get::<u32>().map(i64::from),
        "x" => v.get::<i64>(),
        "t" => v.get::<u64>().and_then(|t| i64::try_from(t).ok()),
        _ => None,
    }
}

/// Boolean hints; some clients send them as integers.
fn flag(v: &glib::Variant) -> bool {
    v.get::<bool>().or_else(|| int(v).map(|i| i != 0)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn introspection_parses() {
        let info = interface_info().expect("interface");
        for method in ["Notify", "CloseNotification", "GetCapabilities", "GetServerInformation"] {
            assert!(info.lookup_method(method).is_some(), "{method}");
        }
        for signal in ["NotificationClosed", "ActionInvoked"] {
            assert!(info.lookup_signal(signal).is_some(), "{signal}");
        }
    }

    #[test]
    fn hint_types() {
        assert_eq!(int(&2u8.to_variant()), Some(2));
        assert_eq!(int(&50i32.to_variant()), Some(50));
        assert_eq!(int(&7u64.to_variant()), Some(7));
        assert_eq!(int(&"2".to_variant()), None);
        assert!(flag(&true.to_variant()));
        assert!(flag(&1i32.to_variant()));
        assert!(!flag(&0u8.to_variant()));
        assert!(!flag(&"yes".to_variant()));
    }

    #[test]
    fn notify_request() {
        let hints: HashMap<String, glib::Variant> = [
            ("urgency", 2u8.to_variant()),
            ("value", 150i32.to_variant()),
            ("synchronous", "vol".to_variant()),
            ("transient", 1i32.to_variant()),
            ("desktop-entry", "org.example.App".to_variant()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let actions = ["default", "", "reply", "Ответить", "odd"].map(String::from).to_vec();
        let req = request(("".into(), 4, "dialog-information".into(), "Hi".into(), "<b>x</b>".into(), actions, hints, -1));
        assert_eq!(req.app_name, "org.example.App");
        assert_eq!(req.replaces_id, 4);
        assert_eq!(req.urgency, Urgency::Critical);
        assert_eq!(req.value, Some(100));
        assert!(req.transient && !req.resident);
        assert_eq!(req.sync_tag.as_deref(), Some("vol"));
        assert_eq!(
            req.actions,
            [("default".to_owned(), "default".to_owned()), ("reply".to_owned(), "Ответить".to_owned())]
        );
        assert!(matches!(req.body, Body::Markup(ref m) if m == "<b>x</b>"));
        assert!(matches!(
            req.icons.as_slice(),
            [Source::Name(name), Source::DesktopEntry(id)] if name == "dialog-information" && id == "org.example.App"
        ));
    }
}
