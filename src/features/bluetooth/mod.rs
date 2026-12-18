//! yamato's own Bluetooth menu, so blueman (and the second tray icon its applet
//! brings) is not needed: the adapter switch, known devices (connect, disconnect,
//! forget) and the ones a scan finds while the panel is open (pair and connect).
//! BlueZ over the system bus; after any signal from org.bluez the whole object list
//! is read again, which for a handful of devices is cheaper than tracking deltas.

mod agent;
mod panel;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib, prelude::*};

pub use agent::{Input, PromptInfo};
use agent::Agent;
use crate::app::Shell;
use crate::util::Subscribers;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Pairing waits for the other side; BlueZ itself gives up after about 30 s.
const SLOW_MS: i32 = 60_000;
const TIMEOUT_MS: i32 = 5_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub path: String,
    pub address: String,
    /// Alias: the user's name for it, else the device's own, else the address.
    pub name: String,
    /// The device told its name; nameless ones (beacons, most BLE noise) are not
    /// worth listing until they are paired.
    pub named: bool,
    /// Freedesktop icon name BlueZ derives from the device class ("audio-headset").
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    pub battery: Option<u8>,
    pub rssi: Option<i16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// An adapter is present (BlueZ runs and found one).
    pub available: bool,
    pub adapter: String,
    pub powered: bool,
    pub discovering: bool,
    pub devices: Vec<Device>,
}

pub struct Bluetooth {
    bus: RefCell<Option<gio::DBusConnection>>,
    agent: Rc<Agent>,
    state: RefCell<State>,
    subscribers: Subscribers<State>,
    queued: Cell<bool>,
    fast_refresh: Cell<bool>,
    _signal: RefCell<Option<gio::SignalSubscription>>,
}

pub fn init(shell: &Shell) {
    shell.provide(Bluetooth::new(shell));
    shell.register_panel("bluetooth", panel::build);
    shell.register_command("bluetooth", "[on|off|toggle]  show adapter/devices or switch power", |shell, args| {
        let bt = shell.get::<Bluetooth>().ok_or("bluetooth service is missing")?;
        let state = bt.state();
        match args.first().map(String::as_str) {
            None => Ok(report(&state)),
            Some(v @ ("on" | "off" | "toggle")) => {
                if !state.available {
                    return Err("no bluetooth adapter".into());
                }
                let target = match v {
                    "on" => true,
                    "off" => false,
                    _ => !state.powered,
                };
                if crate::util::is_test() {
                    return Ok(format!("test mode: would turn bluetooth {}", if target { "on" } else { "off" }));
                }
                bt.set_powered(target, |_| {});
                Ok(if target { "on" } else { "off" }.into())
            }
            Some(other) => Err(format!("bad argument `{other}`, try on|off|toggle")),
        }
    });
}

impl Bluetooth {
    fn new(shell: &Shell) -> Rc<Self> {
        let bt = Rc::new(Self {
            bus: RefCell::new(None),
            agent: Agent::new(shell),
            state: RefCell::default(),
            subscribers: Subscribers::default(),
            queued: Cell::new(false),
            fast_refresh: Cell::new(false),
            _signal: RefCell::new(None),
        });
        let weak = Rc::downgrade(&bt);
        gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
            let (Some(bt), Ok(bus)) = (weak.upgrade(), bus) else { return };
            let w = Rc::downgrade(&bt);
            // Everything BlueZ says: filter out noisy ambient BLE/media updates while panel is closed.
            let signal = bus.subscribe_to_signal(
                Some(BLUEZ),
                None,
                None,
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |sig| {
                    let Some(bt) = w.upgrade() else { return };
                    if !bt.fast_refresh.get() && is_noisy_signal(sig.interface_name, sig.signal_name, sig.parameters) {
                        return;
                    }
                    bt.queue_refresh();
                },
            );
            bt.agent.register(&bus);
            bt._signal.replace(Some(signal));
            bt.bus.replace(Some(bus));
            bt.refresh();
        });
        bt
    }

    pub fn prompt(&self) -> Option<PromptInfo> {
        self.agent.prompt()
    }

    pub fn subscribe_prompt(&self, f: impl Fn(&Option<PromptInfo>) -> glib::ControlFlow + 'static) {
        self.agent.subscribe(f);
    }

    /// See `Agent::respond`: false keeps a request whose typed answer is not valid.
    pub fn respond_prompt(&self, accept: bool, text: &str) -> bool {
        self.agent.respond(accept, text)
    }

    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self, f: impl Fn(&State) -> glib::ControlFlow + 'static) {
        self.subscribers.add(f);
    }

    pub fn set_panel_open(&self, open: bool) {
        self.fast_refresh.set(open);
    }

    /// A burst of signals (a scan reports RSSI many times a second) makes one read.
    /// While the panel is closed, coalesce over 1 s so ambient BLE beacons never
    /// spam `GetManagedObjects` in the background.
    fn queue_refresh(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let delay = if self.fast_refresh.get() {
            Duration::from_millis(150)
        } else {
            Duration::from_millis(1000)
        };
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(delay, move || {
            if let Some(bt) = weak.upgrade() {
                bt.queued.set(false);
                bt.refresh();
            }
        });
    }

    fn refresh(self: &Rc<Self>) {
        let Some(bus) = self.bus.borrow().clone() else { return };
        let weak = Rc::downgrade(self);
        bus.call(
            Some(BLUEZ),
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            None,
            glib::VariantTy::new("(a{oa{sa{sv}}})").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(bt) = weak.upgrade() else { return };
                let state = match reply {
                    Ok(reply) => parse_objects(&reply.child_value(0)),
                    Err(e) => {
                        log::debug!("bluetooth: {e}");
                        State::default()
                    }
                };
                // A pairing the other side started ends without a Pair call of ours:
                // its code goes once the device is paired.
                if let Some(p) = bt.agent.prompt().filter(|p| !p.interactive)
                    && state.devices.iter().any(|d| d.path == p.device_path && d.paired)
                {
                    bt.agent.finish(&p.device_path);
                }
                let changed = !state_visible_eq(&bt.state.borrow(), &state);
                bt.state.replace(state.clone());
                if changed {
                    bt.subscribers.emit(&state);
                }
            },
        );
    }

    fn call(&self, path: &str, iface: &str, method: &str, args: Option<glib::Variant>, slow: bool, done: impl FnOnce(Result<(), String>) + 'static) {
        let Some(bus) = self.bus.borrow().clone() else {
            return done(Err("no system bus".into()));
        };
        bus.call(
            Some(BLUEZ),
            path,
            iface,
            method,
            args.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            if slow { SLOW_MS } else { TIMEOUT_MS },
            gio::Cancellable::NONE,
            move |reply| done(reply.map(|_| ()).map_err(|e| short_error(&e))),
        );
    }

    fn set(&self, path: &str, iface: &str, prop: &str, value: glib::Variant, done: impl FnOnce(Result<(), String>) + 'static) {
        let args = (iface, prop, value).to_variant();
        self.call(path, PROPERTIES, "Set", Some(args), false, done);
    }

    pub fn set_powered(&self, on: bool, done: impl FnOnce(Result<(), String>) + 'static) {
        let adapter = self.state.borrow().adapter.clone();
        self.set(&adapter, ADAPTER, "Powered", on.to_variant(), done);
    }

    pub fn scan(&self, on: bool) {
        let state = self.state.borrow().clone();
        if !state.powered || state.discovering == on {
            return;
        }
        self.call(&state.adapter, ADAPTER, if on { "StartDiscovery" } else { "StopDiscovery" }, None, false, |r| {
            if let Err(e) = r {
                log::debug!("bluetooth: discovery: {e}");
            }
        });
    }

    pub fn connect(&self, device: &Device, done: impl FnOnce(Result<(), String>) + 'static) {
        self.call(&device.path, DEVICE, "Connect", None, true, done);
    }

    pub fn disconnect(&self, device: &Device, done: impl FnOnce(Result<(), String>) + 'static) {
        self.call(&device.path, DEVICE, "Disconnect", None, true, done);
    }

    /// Pair, trust (so it may reconnect by itself), then connect. Without an agent
    /// BlueZ pairs "just works" devices (headphones, mice); one that asks for a PIN
    /// fails with an authentication error.
    pub fn pair(self: &Rc<Self>, device: &Device, done: impl FnOnce(Result<(), String>) + 'static) {
        let (weak, device, path) = (Rc::downgrade(self), device.clone(), device.path.clone());
        let target = path.clone();
        self.call(&target, DEVICE, "Pair", None, true, move |r| {
            let Some(bt) = weak.upgrade() else { return };
            // Paired or not, a code shown for this pairing has served.
            bt.agent.finish(&path);
            if let Err(e) = r {
                return done(Err(e));
            }
            let w = Rc::downgrade(&bt);
            bt.set(&path, DEVICE, "Trusted", true.to_variant(), move |_| {
                if let Some(bt) = w.upgrade() {
                    bt.connect(&device, done);
                }
            });
        });
    }

    pub fn forget(&self, device: &Device, done: impl FnOnce(Result<(), String>) + 'static) {
        let adapter = self.state.borrow().adapter.clone();
        let path = glib::variant::ObjectPath::try_from(device.path.clone()).map_err(|e| e.to_string());
        match path {
            Ok(path) => self.call(&adapter, ADAPTER, "RemoveDevice", Some((path,).to_variant()), false, done),
            Err(e) => done(Err(e)),
        }
    }
}

/// Filters high-frequency BlueZ signals that cannot affect the closed-panel UI:
/// media transport/player ticks and ambient BLE RSSI/manufacturer/service-data noise.
fn is_noisy_signal(iface: &str, name: &str, params: &glib::Variant) -> bool {
    if iface != PROPERTIES || name != "PropertiesChanged" {
        return false;
    }
    let Some(changed_iface) = params.try_child_value(0).and_then(|v| v.str().map(str::to_owned)) else {
        return false;
    };
    if !matches!(changed_iface.as_str(), ADAPTER | DEVICE | BATTERY) {
        return true;
    }
    if changed_iface == DEVICE
        && let Some(dict) = params.try_child_value(1)
        && dict.is_container()
        && params.try_child_value(2).is_none_or(|inv| inv.n_children() == 0)
    {
        let mut saw_any = false;
        let mut only_ambient = true;
        for entry in dict.iter() {
            saw_any = true;
            let key = entry.child_value(0);
            if !matches!(
                key.str(),
                Some("RSSI" | "ManufacturerData" | "ServiceData" | "TxPower" | "AdvertisingData")
            ) {
                only_ambient = false;
                break;
            }
        }
        if saw_any && only_ambient {
            return true;
        }
    }
    false
}

/// Compares Bluetooth state ignoring volatile `rssi` (no UI subscriber displays RSSI).
fn state_visible_eq(a: &State, b: &State) -> bool {
    a.available == b.available
        && a.adapter == b.adapter
        && a.powered == b.powered
        && a.discovering == b.discovering
        && a.devices.len() == b.devices.len()
        && a.devices.iter().zip(&b.devices).all(|(x, y)| {
            x.path == y.path
                && x.address == y.address
                && x.name == y.name
                && x.named == y.named
                && x.icon == y.icon
                && x.paired == y.paired
                && x.connected == y.connected
                && x.battery == y.battery
        })
}

/// `a{oa{sa{sv}}}` from GetManagedObjects: the first adapter and its devices.
fn parse_objects(objects: &glib::Variant) -> State {
    let mut state = State::default();
    let mut devices = Vec::new();
    for object in objects.iter() {
        let path = object.child_value(0).str().unwrap_or_default().to_owned();
        let mut device: Option<Device> = None;
        let mut battery = None;
        for iface in object.child_value(1).iter() {
            let name = iface.child_value(0).str().unwrap_or_default().to_owned();
            let props = glib::VariantDict::new(Some(&iface.child_value(1)));
            match name.as_str() {
                ADAPTER if !state.available => {
                    state.available = true;
                    state.adapter = path.clone();
                    state.powered = get(&props, "Powered").unwrap_or(false);
                    state.discovering = get(&props, "Discovering").unwrap_or(false);
                }
                DEVICE => {
                    let address: String = get(&props, "Address").unwrap_or_default();
                    let named = get::<String>(&props, "Name").is_some_and(|n| !n.is_empty());
                    let name = get::<String>(&props, "Alias")
                        .or_else(|| get(&props, "Name"))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| address.clone());
                    device = Some(Device {
                        path: path.clone(),
                        address,
                        name,
                        named,
                        icon: get(&props, "Icon").unwrap_or_default(),
                        paired: get(&props, "Paired").unwrap_or(false),
                        connected: get(&props, "Connected").unwrap_or(false),
                        battery: None,
                        rssi: get(&props, "RSSI"),
                    });
                }
                BATTERY => battery = get::<u8>(&props, "Percentage"),
                _ => {}
            }
        }
        if let Some(mut device) = device {
            device.battery = battery;
            devices.push(device);
        }
    }
    // Only the first adapter's devices.
    let prefix = format!("{}/", state.adapter);
    devices.retain(|d| state.available && d.path.starts_with(&prefix));
    sort(&mut devices);
    state.devices = devices;
    state
}

fn get<T: glib::variant::FromVariant>(props: &glib::VariantDict, key: &str) -> Option<T> {
    props.lookup_value(key, None).and_then(|v| v.get())
}

/// Connected first, then paired, by name within each. Not by signal: a scan
/// reports RSSI several times a second and the list would keep reordering.
fn sort(devices: &mut [Device]) {
    devices.sort_by(|a, b| {
        (b.connected, b.paired)
            .cmp(&(a.connected, a.paired))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// "GDBus.Error:org.bluez.Error.Failed: br-connection-page-timeout" ->
/// "br-connection-page-timeout".
fn short_error(e: &glib::Error) -> String {
    let text = e.message();
    text.rsplit(": ").next().unwrap_or(text).trim().to_owned()
}

/// Material Symbols glyph for a BlueZ icon name.
pub fn device_glyph(icon: &str) -> &'static str {
    match icon {
        "audio-headset" | "audio-headphones" => "headphones",
        "audio-card" => "speaker",
        "input-mouse" => "mouse",
        "input-keyboard" => "keyboard",
        "input-gaming" => "sports_esports",
        "input-tablet" => "stylus",
        "phone" => "smartphone",
        "computer" => "computer",
        "video-display" => "tv",
        "camera-photo" | "camera-video" => "photo_camera",
        _ => "bluetooth",
    }
}

fn report(state: &State) -> String {
    if !state.available {
        return "no Bluetooth adapter (or bluetoothd is not running)".into();
    }
    let mut lines = vec![format!(
        "adapter {}: {}{}",
        state.adapter,
        if state.powered { "on" } else { "off" },
        if state.discovering { ", scanning" } else { "" }
    )];
    for d in &state.devices {
        let mut flags = vec![if d.connected { "connected" } else if d.paired { "paired" } else { "nearby" }.to_owned()];
        if let Some(b) = d.battery {
            flags.push(format!("{b}%"));
        }
        if let Some(r) = d.rssi {
            flags.push(format!("{r} dBm"));
        }
        lines.push(format!("- {} [{}] {}", d.name, d.address, flags.join(", ")));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Props = HashMap<String, glib::Variant>;

    fn dict(entries: &[(&str, glib::Variant)]) -> Props {
        entries.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn parses_adapter_and_devices() {
        let adapter = dict(&[("Powered", true.to_variant()), ("Discovering", false.to_variant())]);
        let headset = dict(&[
            ("Address", "AA:BB:CC:00:11:22".to_variant()),
            ("Name", "WH-1000XM4".to_variant()),
            ("Alias", "WH-1000XM4".to_variant()),
            ("Icon", "audio-headset".to_variant()),
            ("Paired", true.to_variant()),
            ("Connected", true.to_variant()),
        ]);
        let nearby = dict(&[
            ("Address", "11:22:33:44:55:66".to_variant()),
            ("Paired", false.to_variant()),
            ("RSSI", (-60i16).to_variant()),
        ]);
        let battery = dict(&[("Percentage", 80u8.to_variant())]);
        let ifaces = |list: Vec<(&str, Props)>| -> HashMap<String, Props> {
            list.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
        };
        let object = |path: &str, list| (glib::variant::ObjectPath::try_from(path.to_owned()).unwrap(), ifaces(list));
        let objects: HashMap<_, _> = [
            object("/org/bluez/hci0", vec![(ADAPTER, adapter)]),
            object("/org/bluez/hci0/dev_AA", vec![(DEVICE, headset), (BATTERY, battery)]),
            object("/org/bluez/hci0/dev_11", vec![(DEVICE, nearby)]),
        ]
        .into_iter()
        .collect();
        let state = parse_objects(&objects.to_variant());
        assert!(state.available && state.powered && !state.discovering);
        assert_eq!(state.adapter, "/org/bluez/hci0");
        let names: Vec<_> = state.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["WH-1000XM4", "11:22:33:44:55:66"], "connected first, nameless shows the address");
        assert_eq!(state.devices[0].battery, Some(80));
        assert_eq!(state.devices[1].rssi, Some(-60));
        assert!(state.devices[0].named && !state.devices[1].named);
    }

    #[test]
    fn no_adapter_is_unavailable() {
        let objects: HashMap<glib::variant::ObjectPath, HashMap<String, Props>> = Default::default();
        assert!(!parse_objects(&objects.to_variant()).available);
    }
}
