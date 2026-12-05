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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptInfo {
    pub device_path: String,
    pub message: String,
    pub code: Option<String>,
    /// True when the user must click Confirm or Reject; false for display-only codes.
    pub interactive: bool,
}

struct Pending {
    info: PromptInfo,
    invocation: Option<gio::DBusMethodInvocation>,
}

pub struct Agent {
    shell: Shell,
    pending: RefCell<Option<Pending>>,
    changed: Subscribers<Option<PromptInfo>>,
    _registration: RefCell<Option<gio::RegistrationId>>,
}

impl Agent {
    pub fn new(shell: &Shell) -> Rc<Self> {
        Rc::new(Self {
            shell: shell.clone(),
            pending: RefCell::new(None),
            changed: Subscribers::default(),
            _registration: RefCell::new(None),
        })
    }

    pub fn prompt(&self) -> Option<PromptInfo> {
        self.pending.borrow().as_ref().map(|p| p.info.clone())
    }

    pub fn subscribe(&self, f: impl Fn(&Option<PromptInfo>) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    pub fn register(self: &Rc<Self>, bus: &gio::DBusConnection) {
        if util::is_test() {
            return;
        }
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

    pub fn respond(&self, accept: bool) {
        let pending = self.pending.borrow_mut().take();
        if let Some(Pending { invocation: Some(inv), .. }) = pending {
            if accept {
                inv.return_value(None);
            } else {
                inv.return_dbus_error("org.bluez.Error.Rejected", "Rejected by user");
            }
        }
        self.changed.emit(&None);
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
        if !self.shell.is_panel_open("bluetooth") {
            let body = match &info.code {
                Some(c) => format!("{}\nCode: {c}", info.message),
                None => info.message.clone(),
            };
            self.shell.notify_critical("Bluetooth Pairing", &body);
            let _ = self.shell.open_panel("bluetooth");
        }
        self.pending.replace(Some(Pending { info: info.clone(), invocation }));
        self.changed.emit(&Some(info));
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
                    },
                    None,
                );
                inv.return_value(None);
            }
            "RequestPinCode" => {
                inv.return_value(Some(&("0000",).to_variant()));
            }
            "RequestPasskey" => {
                inv.return_value(Some(&(0u32,).to_variant()));
            }
            _ => {
                inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method);
            }
        }
    }
}
