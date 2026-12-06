//! BlueZ `org.bluez.Agent1` over the system bus so Bluetooth devices requiring
//! PIN / passkey confirmation (phones, keyboards, some controllers) pair natively
//! inside the Bluetooth panel without blueman.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use crate::app::Shell;
use crate::util::{self, Subscribers};

const BLUEZ: &str = "org.bluez";
const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const AGENT_PATH: &str = "/dev/yamato/BluetoothAgent";
const AGENT_IFACE: &str = "org.bluez.Agent1";

const XML: &str = r#"<node>
  <interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="RequestPinCode">
      <arg direction="in" type="o" name="device"/>
      <arg direction="out" type="s" name="pincode"/>
    </method>
    <method name="DisplayPinCode">
      <arg direction="in" type="o" name="device"/>
      <arg direction="in" type="s" name="pincode"/>
    </method>
    <method name="RequestPasskey">
      <arg direction="in" type="o" name="device"/>
      <arg direction="out" type="u" name="passkey"/>
    </method>
    <method name="DisplayPasskey">
      <arg direction="in" type="o" name="device"/>
      <arg direction="in" type="u" name="passkey"/>
      <arg direction="in" type="q" name="entered"/>
    </method>
    <method name="RequestConfirmation">
      <arg direction="in" type="o" name="device"/>
      <arg direction="in" type="u" name="passkey"/>
    </method>
    <method name="RequestAuthorization">
      <arg direction="in" type="o" name="device"/>
    </method>
    <method name="AuthorizeService">
      <arg direction="in" type="o" name="device"/>
      <arg direction="in" type="s" name="uuid"/>
    </method>
    <method name="Cancel"/>
  </interface>
</node>"#;

/// What the user types for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A legacy PIN: 1 to 16 characters.
    Pin,
    /// A passkey: a number from 0 to 999999.
    Passkey,
}

impl Input {
    /// The D-Bus reply for `text`, or `None` while it is not a valid answer.
    pub fn reply(self, text: &str) -> Option<glib::Variant> {
        let text = text.trim();
        match self {
            Input::Pin => (1..=16).contains(&text.chars().count()).then(|| (text,).to_variant()),
            Input::Passkey => (!text.is_empty() && text.len() <= 6 && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| text.parse::<u32>().ok())
                .flatten()
                .map(|n| (n,).to_variant()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptInfo {
    pub device_path: String,
    pub message: String,
    pub code: Option<String>,
    /// True when the user must click Confirm or Reject; false for display-only codes.
    pub interactive: bool,
    /// Something to type before Confirm: a PIN or a passkey the device shows.
    pub input: Option<Input>,
}

struct Pending {
    info: PromptInfo,
    invocation: Option<gio::DBusMethodInvocation>,
}

/// A display-only code goes when pairing ends; BlueZ says nothing to the agent
/// then, so it also goes by itself after this long.
const DISPLAY_FOR: std::time::Duration = std::time::Duration::from_secs(60);

pub struct Agent {
    me: std::rc::Weak<Agent>,
    shell: Shell,
    pending: RefCell<Option<Pending>>,
    changed: Subscribers<Option<PromptInfo>>,
    _registration: RefCell<Option<gio::RegistrationId>>,
}

impl Agent {
    pub fn new(shell: &Shell) -> Rc<Self> {
        Rc::new_cyclic(|me| Self {
            me: me.clone(),
            shell: shell.clone(),
            pending: RefCell::new(None),
            changed: Subscribers::default(),
            _registration: RefCell::new(None),
        })
    }

    fn me(&self) -> Rc<Agent> {
        self.me.upgrade().expect("agent alive while it runs")
    }

    pub fn prompt(&self) -> Option<PromptInfo> {
        self.pending.borrow().as_ref().map(|p| p.info.clone())
    }

    pub fn subscribe(&self, f: impl Fn(&Option<PromptInfo>) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    pub fn register(self: &Rc<Self>, bus: &gio::DBusConnection) {
        // A test instance answers on the private test bus only, so a pairing can be
        // played through it with gdbus; it never becomes the system's agent.
        let test = util::is_test();
        let bus = if test {
            if std::env::var_os("YAMATO_PRIVATE_BUS").is_none_or(|v| v != "1") {
                return;
            }
            match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
                Ok(b) => b,
                Err(e) => return log::debug!("bluetooth: test agent bus: {e}"),
            }
        } else {
            bus.clone()
        };
        let bus = &bus;
        let Ok(node) = gio::DBusNodeInfo::for_xml(XML) else {
            log::warn!("bluetooth: agent XML failed to parse");
            return;
        };
        let Some(iface) = node.lookup_interface(AGENT_IFACE) else {
            return;
        };
        let agent = self.clone();
        let reg = bus
            .register_object(AGENT_PATH, &iface)
            .method_call(move |_, _, _, _, method, params, inv| agent.handle(method, &params, inv))
            .build();
        match reg {
            Ok(id) => {
                self._registration.replace(Some(id));
            }
            Err(e) => {
                log::debug!("bluetooth: agent register_object: {e}");
                return;
            }
        }
        if test {
            log::info!("bluetooth: test agent at {AGENT_PATH} on the private bus");
            return;
        }
        let Ok(path) = glib::variant::ObjectPath::try_from(AGENT_PATH) else { return };
        let args = (path.clone(), "KeyboardDisplay").to_variant();
        let bus_def = bus.clone();
        bus.call(
            Some(BLUEZ),
            "/org/bluez",
            AGENT_MANAGER,
            "RegisterAgent",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            5_000,
            gio::Cancellable::NONE,
            move |res| match res {
                Ok(_) => {
                    log::info!("bluetooth: registered org.bluez.Agent1");
                    let def_args = (path,).to_variant();
                    bus_def.call(
                        Some(BLUEZ),
                        "/org/bluez",
                        AGENT_MANAGER,
                        "RequestDefaultAgent",
                        Some(&def_args),
                        None,
                        gio::DBusCallFlags::NONE,
                        5_000,
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
                Err(e) => log::debug!("bluetooth: RegisterAgent: {e}"),
            },
        );
    }

    /// Confirm (with what was typed, for a PIN or passkey request) or reject. A typed
    /// answer that is not valid keeps the request open and returns false.
    pub fn respond(&self, accept: bool, text: &str) -> bool {
        let reply = match self.pending.borrow().as_ref() {
            None => return true,
            Some(p) => match (accept, p.info.input) {
                (true, Some(input)) => match input.reply(text) {
                    Some(v) => Some(v),
                    None => return false,
                },
                _ => None,
            },
        };
        let pending = self.pending.borrow_mut().take();
        if let Some(Pending { invocation: Some(inv), .. }) = pending {
            if accept {
                inv.return_value(reply.as_ref());
            } else {
                inv.return_dbus_error("org.bluez.Error.Rejected", "Rejected by user");
            }
        }
        self.changed.emit(&None);
        true
    }

    /// Pairing with `device` is over (paired, failed or cancelled): its request goes.
    pub fn finish(&self, device: &str) {
        let ours = self.pending.borrow().as_ref().is_some_and(|p| p.info.device_path == device);
        if ours {
            self.clear_pending();
        }
    }

    fn clear_pending(&self) {
        if let Some(Pending { invocation: Some(inv), .. }) = self.pending.borrow_mut().take() {
            inv.return_dbus_error("org.bluez.Error.Canceled", "Canceled");
        }
        self.changed.emit(&None);
    }

    fn set_pending(&self, info: PromptInfo, invocation: Option<gio::DBusMethodInvocation>) {
        if let Some(Pending { invocation: Some(old), .. }) = self.pending.borrow_mut().take() {
            old.return_dbus_error("org.bluez.Error.Canceled", "Superseded");
        }
        // The request shows in the Bluetooth panel; a notification only when the
        // panel cannot open, or it covers the very prompt it announces.
        if !self.shell.is_panel_open("bluetooth") && self.shell.open_panel("bluetooth").is_err() {
            let body = match &info.code {
                Some(c) => format!("{}\nCode: {c}", info.message),
                None => info.message.clone(),
            };
            self.shell.notify_critical("Bluetooth Pairing", &body);
        }
        let display_only = invocation.is_none();
        self.pending.replace(Some(Pending { info: info.clone(), invocation }));
        self.changed.emit(&Some(info.clone()));
        if display_only {
            let weak = Rc::downgrade(&self.me());
            glib::timeout_add_local_once(DISPLAY_FOR, move || {
                let Some(agent) = weak.upgrade() else { return };
                let same = agent.pending.borrow().as_ref().is_some_and(|p| p.info == info && p.invocation.is_none());
                if same {
                    agent.clear_pending();
                }
            });
        }
    }

    fn handle(&self, method: &str, params: &glib::Variant, inv: gio::DBusMethodInvocation) {
        match method {
            "Release" | "Cancel" => {
                self.clear_pending();
                inv.return_value(None);
            }
            "RequestConfirmation" => {
                let (dev, passkey) = params.get::<(String, u32)>().unwrap_or_default();
                let code = format!("{passkey:06}");
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Confirm matching passkey on device".into(),
                        code: Some(code),
                        interactive: true,
                        input: None,
                    },
                    Some(inv),
                );
            }
            "RequestAuthorization" => {
                let (dev,) = params.get::<(String,)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Allow pairing request?".into(),
                        code: None,
                        interactive: true,
                        input: None,
                    },
                    Some(inv),
                );
            }
            "AuthorizeService" => {
                let (dev, uuid) = params.get::<(String, String)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: format!("Authorize service {uuid}?"),
                        code: None,
                        interactive: true,
                        input: None,
                    },
                    Some(inv),
                );
            }
            "DisplayPinCode" => {
                let (dev, pincode) = params.get::<(String, String)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Type PIN on the device and press Enter".into(),
                        code: Some(pincode),
                        interactive: false,
                        input: None,
                    },
                    None,
                );
                inv.return_value(None);
            }
            "DisplayPasskey" => {
                let (dev, passkey, _entered) = params.get::<(String, u32, u16)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Type passkey on the device and press Enter".into(),
                        code: Some(format!("{passkey:06}")),
                        interactive: false,
                        input: None,
                    },
                    None,
                );
                inv.return_value(None);
            }
            // The device shows a code (or has a fixed one in its manual) and the user
            // types it here; nothing is ever answered for them.
            "RequestPinCode" => {
                let (dev,) = params.get::<(String,)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Enter the PIN for this device".into(),
                        code: None,
                        interactive: true,
                        input: Some(Input::Pin),
                    },
                    Some(inv),
                );
            }
            "RequestPasskey" => {
                let (dev,) = params.get::<(String,)>().unwrap_or_default();
                self.set_pending(
                    PromptInfo {
                        device_path: dev,
                        message: "Enter the passkey the device shows".into(),
                        code: None,
                        interactive: true,
                        input: Some(Input::Passkey),
                    },
                    Some(inv),
                );
            }
            _ => {
                inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Input;

    #[test]
    fn typed_answers() {
        assert_eq!(Input::Pin.reply(" 1234 ").and_then(|v| v.get::<(String,)>()), Some(("1234".into(),)));
        assert!(Input::Pin.reply("").is_none());
        assert!(Input::Pin.reply("12345678901234567").is_none());
        assert_eq!(Input::Passkey.reply("012345").and_then(|v| v.get::<(u32,)>()), Some((12345,)));
        assert!(Input::Passkey.reply("1234567").is_none());
        assert!(Input::Passkey.reply("12a4").is_none());
        assert!(Input::Passkey.reply("").is_none());
    }
}
