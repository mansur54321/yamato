//! NetworkManager on the system bus, read-only. Every object of interest is read
//! once with `GetAll` and then kept current by its `PropertiesChanged` signal; when
//! a path property changes, the set of watched objects is recomputed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::net::Ipv6Addr;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use crate::util::Subscribers;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRED: &str = "org.freedesktop.NetworkManager.Device.Wired";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
const IP6: &str = "org.freedesktop.NetworkManager.IP6Config";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const TIMEOUT_MS: i32 = 10_000;

const AC_ACTIVATED: u32 = 2;
const DEVICE_ETHERNET: u32 = 1;
const DEVICE_WIFI: u32 = 2;
const DEVICE_WIREGUARD: u32 = 29;
const IFACE_UP: u32 = 0x1;

type Props = HashMap<String, glib::Variant>;
type Key = (String, &'static str);
type Cache = HashMap<Key, Props>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetState {
    /// NetworkManager is on the bus and has been read.
    pub available: bool,
    pub state: u32,
    pub connectivity: u32,
    pub wireless_enabled: Option<bool>,
    pub wireless_hw_enabled: Option<bool>,
    pub primary: Option<Primary>,
    pub others: Vec<Conn>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conn {
    pub name: String,
    /// NetworkManager connection type: "802-3-ethernet", "wireguard", "vpn"…
    pub kind: String,
    pub iface: String,
    pub activated: bool,
    /// False for a tunnel NetworkManager only sees (wg-quick, systemd-networkd).
    pub managed: bool,
    pub ip4: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Primary {
    pub conn: Conn,
    pub ip6: Vec<String>,
    pub gateway: String,
    pub dns: Vec<String>,
    pub link: Link,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    None,
    /// Speed in Mb/s, 0 when unknown.
    Wired { speed: u32 },
    /// Strength in percent, bitrate in kb/s.
    Wifi { ssid: String, strength: u8, bitrate: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Offline,
    Connecting,
    Limited,
    Online,
}

impl NetState {
    pub fn status(&self) -> Status {
        match (self.state, self.connectivity) {
            (0..=30, _) => Status::Offline,
            (40, _) => Status::Connecting,
            (50 | 60, _) | (_, 2 | 3) => Status::Limited,
            _ => Status::Online,
        }
    }

    /// Active VPNs, including WireGuard and the temporary desktop VLESS interface.
    pub fn tunnels(&self) -> impl Iterator<Item = &Conn> {
        self.primary
            .iter()
            .map(|p| &p.conn)
            .chain(&self.others)
            .filter(|c| c.activated && (matches!(c.kind.as_str(), "wireguard" | "vpn")
                || (c.kind == "tun" && c.iface == "yamato-vless")))
    }
}

struct Watch {
    id: u64,
    _signal: gio::SignalSubscription,
}

pub struct Network {
    bus: RefCell<Option<gio::DBusConnection>>,
    cache: RefCell<Cache>,
    watches: RefCell<HashMap<Key, Watch>>,
    next_id: Cell<u64>,
    state: RefCell<NetState>,
    queued: Cell<bool>,
    changed: Subscribers<NetState>,
}

impl Network {
    pub fn new() -> Rc<Self> {
        let network = Rc::new(Self {
            bus: RefCell::new(None),
            cache: RefCell::default(),
            watches: RefCell::default(),
            next_id: Cell::new(0),
            state: RefCell::default(),
            queued: Cell::new(false),
            changed: Subscribers::default(),
        });
        let weak = Rc::downgrade(&network);
        gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| match bus {
            Ok(bus) => {
                if let Some(network) = weak.upgrade() {
                    network.attach(bus);
                }
            }
            Err(e) => log::warn!("network: no system bus: {e}"),
        });
        network
    }

    pub fn state(&self) -> NetState {
        self.state.borrow().clone()
    }

    /// Calls `f` now and on every change until it returns `Break`.
    pub fn subscribe(&self, f: impl Fn(&NetState) -> glib::ControlFlow + 'static) {
        if f(&self.state()).is_continue() {
            self.changed.add(f);
        }
    }

    /// Toggles NetworkManager's `WirelessEnabled` property using the shared bus connection.
    pub fn set_wifi_enabled(&self, on: bool) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let args = (NM, "WirelessEnabled", on.to_variant()).to_variant();
        bus.call(
            Some(NM),
            NM_PATH,
            PROPERTIES,
            "Set",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            |reply| {
                if let Err(e) = reply {
                    log::debug!("network: set WirelessEnabled: {e}");
                }
            },
        );
    }

    fn attach(self: &Rc<Self>, bus: gio::DBusConnection) {
        *self.bus.borrow_mut() = Some(bus.clone());
        let (appeared, vanished) = (Rc::downgrade(self), Rc::downgrade(self));
        // The service lives as long as the shell, so the watch is never removed.
        crate::dbus::watch_service(
            &bus,
            NM,
            move |_, _, _| {
                if let Some(network) = appeared.upgrade() {
                    network.sync();
                }
            },
            move |_, _| {
                if let Some(network) = vanished.upgrade() {
                    network.reset();
                }
            },
        );
    }

    /// Watches exactly the objects the current cache points at.
    fn sync(self: &Rc<Self>) {
        let wanted = wanted(&self.cache.borrow());
        self.cache.borrow_mut().retain(|key, _| wanted.contains(key));
        self.watches.borrow_mut().retain(|key, _| wanted.contains(key));
        for key in wanted {
            if !self.watches.borrow().contains_key(&key) {
                self.watch(key);
            }
        }
        self.queue_emit();
    }

    fn reset(self: &Rc<Self>) {
        self.watches.borrow_mut().clear();
        self.cache.borrow_mut().clear();
        self.queue_emit();
    }

    fn watch(self: &Rc<Self>, key: Key) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        let weak = Rc::downgrade(self);
        let signal_key = key.clone();
        let signal = bus.subscribe_to_signal(
            Some(NM),
            Some(PROPERTIES),
            Some("PropertiesChanged"),
            Some(&key.0),
            Some(key.1),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some(network) = weak.upgrade() {
                    network.on_changed(&signal_key, signal.parameters);
                }
            },
        );
        self.watches.borrow_mut().insert(key.clone(), Watch { id, _signal: signal });

        let (weak, path) = (Rc::downgrade(self), key.0.clone());
        bus.call(
            Some(NM),
            &path,
            PROPERTIES,
            "GetAll",
            Some(&(key.1,).to_variant()),
            glib::VariantTy::new("(a{sv})").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(network) = weak.upgrade() else {
                    return;
                };
                // A failed read still counts as loaded, so the state is not held back.
                let props = match reply {
                    Ok(reply) => reply.child_value(0).get::<Props>().unwrap_or_default(),
                    Err(e) => {
                        log::debug!("network: GetAll {} on {}: {e}", key.1, key.0);
                        Props::new()
                    }
                };
                network.loaded(&key, id, props);
            },
        );
    }

    fn loaded(self: &Rc<Self>, key: &Key, id: u64, props: Props) {
        if self.watches.borrow().get(key).is_none_or(|w| w.id != id) {
            return;
        }
        self.cache.borrow_mut().insert(key.clone(), props);
        self.sync();
    }

    fn on_changed(self: &Rc<Self>, key: &Key, params: &glib::Variant) {
        let Some(changed) = params.try_child_value(1).and_then(|v| v.get::<Props>()) else {
            return;
        };
        let mut topology = false;
        let mut any_diff = false;
        {
            let mut cache = self.cache.borrow_mut();
            let Some(props) = cache.get_mut(key) else {
                return;
            };
            for (k, v) in changed {
                if props.get(&k) != Some(&v) {
                    any_diff = true;
                    if is_topology_prop(&k) {
                        topology = true;
                    }
                    props.insert(k, v);
                }
            }
        }
        if topology {
            self.sync();
        } else if any_diff {
            self.queue_emit();
        }
    }

    fn queue_emit(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(network) = weak.upgrade() {
                network.queued.set(false);
                network.emit();
            }
        });
    }

    fn emit(&self) {
        // While objects are still loading the last reply emits, so nothing flickers.
        if self.watches.borrow().len() > self.cache.borrow().len() {
            return;
        }
        let state = derive(&self.cache.borrow());
        if *self.state.borrow() == state {
            return;
        }
        *self.state.borrow_mut() = state.clone();
        self.changed.emit(&state);
    }
}

fn root_key() -> Key {
    (NM_PATH.to_owned(), NM)
}

/// Properties that can change the set of watched NetworkManager objects.
fn is_topology_prop(name: &str) -> bool {
    matches!(
        name,
        "PrimaryConnection"
            | "ActiveConnections"
            | "Devices"
            | "ActiveConnection"
            | "ActiveAccessPoint"
            | "Ip4Config"
            | "Ip6Config"
            | "InterfaceFlags"
            | "DeviceType"
    )
}

fn wanted(cache: &Cache) -> HashSet<Key> {
    let mut keys = HashSet::from([root_key()]);
    let Some(root) = cache.get(&root_key()) else {
        return keys;
    };
    let primary = path_prop(root, "PrimaryConnection");
    for ac in paths_prop(root, "ActiveConnections") {
        keys.insert((ac.clone(), ACTIVE));
        let Some(props) = cache.get(&(ac.clone(), ACTIVE)) else {
            continue;
        };
        if let Some(ip4) = path_prop(props, "Ip4Config") {
            keys.insert((ip4, IP4));
        }
        if primary.as_ref() != Some(&ac) {
            continue;
        }
        if let Some(ip6) = path_prop(props, "Ip6Config") {
            keys.insert((ip6, IP6));
        }
        let Some(dev) = paths_prop(props, "Devices").into_iter().next() else {
            continue;
        };
        match cache.get(&(dev.clone(), DEVICE)).map(|d| u32_prop(d, "DeviceType")) {
            Some(DEVICE_ETHERNET) => {
                keys.insert((dev, WIRED));
            }
            Some(DEVICE_WIFI) => {
                if let Some(wifi) = cache.get(&(dev.clone(), WIRELESS))
                    && let Some(ap) = path_prop(wifi, "ActiveAccessPoint")
                {
                    keys.insert((ap, AP));
                }
                keys.insert((dev, WIRELESS));
            }
            _ => {}
        }
    }
    for dev in paths_prop(root, "Devices") {
        if let Some(props) = cache.get(&(dev.clone(), DEVICE))
            && is_outside_tunnel(props)
            && let Some(ip4) = path_prop(props, "Ip4Config")
        {
            keys.insert((ip4, IP4));
        }
        keys.insert((dev, DEVICE));
    }
    keys
}

/// A WireGuard link that is up but has no NetworkManager connection (wg-quick).
fn is_outside_tunnel(device: &Props) -> bool {
    u32_prop(device, "DeviceType") == DEVICE_WIREGUARD
        && u32_prop(device, "InterfaceFlags") & IFACE_UP != 0
        && path_prop(device, "ActiveConnection").is_none()
}

fn derive(cache: &Cache) -> NetState {
    let Some(root) = cache.get(&root_key()) else {
        return NetState::default();
    };
    let primary_path = path_prop(root, "PrimaryConnection");
    let mut primary = None;
    let mut others = Vec::new();
    let mut seen = HashSet::new();
    for ac in paths_prop(root, "ActiveConnections") {
        let Some(props) = cache.get(&(ac.clone(), ACTIVE)) else {
            continue;
        };
        if str_prop(props, "Type") == "loopback" {
            continue;
        }
        let device = paths_prop(props, "Devices").into_iter().next();
        let device_props = device.as_ref().and_then(|d| cache.get(&(d.clone(), DEVICE)));
        let iface = device_props.map(iface_name).unwrap_or_default();
        seen.insert(iface.clone());
        let conn = Conn {
            name: str_prop(props, "Id"),
            kind: str_prop(props, "Type"),
            iface,
            activated: u32_prop(props, "State") == AC_ACTIVATED,
            managed: true,
            ip4: config(cache, props, "Ip4Config", IP4)
                .map(|c| address_list(c, "AddressData"))
                .unwrap_or_default(),
        };
        if primary_path.as_ref() == Some(&ac) {
            let link = match (device, device_props) {
                (Some(dev), Some(d)) => link(cache, &dev, d),
                _ => Link::None,
            };
            primary = Some(primary_details(cache, props, conn, link));
        } else {
            others.push(conn);
        }
    }
    for dev in paths_prop(root, "Devices") {
        let Some(props) = cache.get(&(dev, DEVICE)) else {
            continue;
        };
        let iface = iface_name(props);
        if is_outside_tunnel(props) && seen.insert(iface.clone()) {
            others.push(Conn {
                name: iface.clone(),
                kind: "wireguard".into(),
                iface,
                activated: true,
                managed: false,
                ip4: config(cache, props, "Ip4Config", IP4)
                    .map(|c| address_list(c, "AddressData"))
                    .unwrap_or_default(),
            });
        }
    }
    NetState {
        available: true,
        state: u32_prop(root, "State"),
        connectivity: u32_prop(root, "Connectivity"),
        wireless_enabled: root.get("WirelessEnabled").and_then(|v| v.get::<bool>()),
        wireless_hw_enabled: root.get("WirelessHardwareEnabled").and_then(|v| v.get::<bool>()),
        primary,
        others,
    }
}

fn primary_details(cache: &Cache, ac: &Props, conn: Conn, link: Link) -> Primary {
    let ip4 = config(cache, ac, "Ip4Config", IP4);
    let ip6 = config(cache, ac, "Ip6Config", IP6);
    let mut ip6_addresses = ip6.map(|c| address_list(c, "AddressData")).unwrap_or_default();
    // Link-local addresses are noise next to a routable one.
    if ip6_addresses.iter().any(|a| !is_link_local(a)) {
        ip6_addresses.retain(|a| !is_link_local(a));
    }
    let gateway = [ip4, ip6]
        .into_iter()
        .flatten()
        .map(|c| str_prop(c, "Gateway"))
        .find(|g| !g.is_empty())
        .unwrap_or_default();
    let mut dns = ip4.map(|c| address_list(c, "NameserverData")).unwrap_or_default();
    dns.extend(ip6.map(ip6_nameservers).unwrap_or_default());
    Primary { conn, ip6: ip6_addresses, gateway, dns, link }
}

fn link(cache: &Cache, dev: &str, device: &Props) -> Link {
    match u32_prop(device, "DeviceType") {
        DEVICE_ETHERNET => Link::Wired {
            speed: cache.get(&(dev.to_owned(), WIRED)).map_or(0, |w| u32_prop(w, "Speed")),
        },
        DEVICE_WIFI => {
            let wifi = cache.get(&(dev.to_owned(), WIRELESS));
            let ap = wifi
                .and_then(|w| path_prop(w, "ActiveAccessPoint"))
                .and_then(|ap| cache.get(&(ap, AP)));
            Link::Wifi {
                ssid: ap
                    .and_then(|ap| ap.get("Ssid"))
                    .and_then(|v| v.fixed_array::<u8>().ok().map(|b| String::from_utf8_lossy(b).into_owned()))
                    .unwrap_or_default(),
                strength: ap.and_then(|ap| ap.get("Strength")).and_then(|v| v.get::<u8>()).unwrap_or(0),
                bitrate: wifi.map_or(0, |w| u32_prop(w, "Bitrate")),
            }
        }
        _ => Link::None,
    }
}

fn config<'a>(cache: &'a Cache, owner: &Props, prop: &str, iface: &'static str) -> Option<&'a Props> {
    cache.get(&(path_prop(owner, prop)?, iface))
}

fn iface_name(device: &Props) -> String {
    Some(str_prop(device, "IpInterface"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| str_prop(device, "Interface"))
}

fn u32_prop(props: &Props, name: &str) -> u32 {
    props.get(name).and_then(|v| v.get::<u32>()).unwrap_or(0)
}

fn str_prop(props: &Props, name: &str) -> String {
    props.get(name).and_then(|v| v.str()).unwrap_or_default().to_owned()
}

/// An object path property; NetworkManager's "/" means none.
fn path_prop(props: &Props, name: &str) -> Option<String> {
    props.get(name).and_then(|v| v.str()).filter(|p| p.len() > 1).map(str::to_owned)
}

fn paths_prop(props: &Props, name: &str) -> Vec<String> {
    props
        .get(name)
        .filter(|v| v.is_container())
        .map(|v| v.iter().filter_map(|p| p.str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// `aa{sv}` entries with "address" and an optional "prefix", as "addr/prefix".
fn address_list(props: &Props, name: &str) -> Vec<String> {
    let Some(list) = props.get(name).and_then(|v| v.get::<Vec<Props>>()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|entry| {
            let address = entry.get("address")?.str()?;
            Some(match entry.get("prefix").and_then(|p| p.get::<u32>()) {
                Some(prefix) => format!("{address}/{prefix}"),
                None => address.to_owned(),
            })
        })
        .collect()
}

fn ip6_nameservers(props: &Props) -> Vec<String> {
    let Some(list) = props.get("Nameservers").filter(|v| v.is_container()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| <[u8; 16]>::try_from(v.fixed_array::<u8>().ok()?).ok())
        .map(|bytes| Ipv6Addr::from(bytes).to_string())
        .collect()
}

fn is_link_local(address: &str) -> bool {
    let ip = address.split('/').next().unwrap_or_default();
    ip.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_unicast_link_local())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> glib::Variant {
        glib::variant::ObjectPath::try_from(p.to_owned()).unwrap().to_variant()
    }

    fn paths(list: &[&str]) -> glib::Variant {
        list.iter()
            .map(|p| glib::variant::ObjectPath::try_from((*p).to_owned()).unwrap())
            .collect::<Vec<_>>()
            .to_variant()
    }

    fn props(entries: Vec<(&str, glib::Variant)>) -> Props {
        entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
    }

    fn address(addr: &str, prefix: u32) -> Props {
        props(vec![("address", addr.to_variant()), ("prefix", prefix.to_variant())])
    }

    /// Wired primary, one NetworkManager WireGuard connection and one wg-quick tunnel.
    fn cache() -> Cache {
        let mut cache = Cache::new();
        cache.insert(
            root_key(),
            props(vec![
                ("State", 70u32.to_variant()),
                ("Connectivity", 4u32.to_variant()),
                ("PrimaryConnection", path("/ac/1")),
                ("ActiveConnections", paths(&["/ac/1", "/ac/2", "/ac/lo"])),
                ("Devices", paths(&["/dev/eth", "/dev/wg", "/dev/wgq", "/dev/lo"])),
            ]),
        );
        let ac = |id: &str, kind: &str, dev: &str, ip4: &str| {
            props(vec![
                ("Id", id.to_variant()),
                ("Type", kind.to_variant()),
                ("State", 2u32.to_variant()),
                ("Devices", paths(&[dev])),
                ("Ip4Config", path(ip4)),
                ("Ip6Config", path("/ip6/1")),
            ])
        };
        cache.insert(("/ac/1".into(), ACTIVE), ac("Home", "802-3-ethernet", "/dev/eth", "/ip4/1"));
        cache.insert(("/ac/2".into(), ACTIVE), ac("Tunnel", "wireguard", "/dev/wg", "/"));
        cache.insert(("/ac/lo".into(), ACTIVE), ac("lo", "loopback", "/dev/lo", "/"));
        let dev = |iface: &str, kind: u32, ac: &str, ip4: &str| {
            props(vec![
                ("Interface", iface.to_variant()),
                ("DeviceType", kind.to_variant()),
                ("InterfaceFlags", 0x10003u32.to_variant()),
                ("ActiveConnection", path(ac)),
                ("Ip4Config", path(ip4)),
            ])
        };
        cache.insert(("/dev/eth".into(), DEVICE), dev("eth0", 1, "/ac/1", "/ip4/1"));
        cache.insert(("/dev/wg".into(), DEVICE), dev("wg0", 29, "/ac/2", "/"));
        cache.insert(("/dev/wgq".into(), DEVICE), dev("wg1", 29, "/", "/ip4/2"));
        cache.insert(("/dev/lo".into(), DEVICE), dev("lo", 32, "/ac/lo", "/"));
        cache.insert(("/dev/eth".into(), WIRED), props(vec![("Speed", 1000u32.to_variant())]));
        cache.insert(
            ("/ip4/1".into(), IP4),
            props(vec![
                ("AddressData", vec![address("192.0.2.10", 24)].to_variant()),
                ("Gateway", "192.0.2.1".to_variant()),
                (
                    "NameserverData",
                    vec![props(vec![("address", "192.0.2.53".to_variant())])].to_variant(),
                ),
            ]),
        );
        cache.insert(
            ("/ip4/2".into(), IP4),
            props(vec![("AddressData", vec![address("10.0.0.2", 32)].to_variant())]),
        );
        let dns6: Vec<Vec<u8>> = vec!["2001:db8::53".parse::<Ipv6Addr>().unwrap().octets().to_vec()];
        cache.insert(
            ("/ip6/1".into(), IP6),
            props(vec![
                ("AddressData", vec![address("fe80::1", 64), address("2001:db8::10", 64)].to_variant()),
                ("Gateway", "".to_variant()),
                ("Nameservers", dns6.to_variant()),
            ]),
        );
        cache
    }

    #[test]
    fn wanted_follows_paths() {
        let mut cache = Cache::new();
        assert_eq!(wanted(&cache), HashSet::from([root_key()]));
        cache = super::tests::cache();
        let keys = wanted(&cache);
        for key in [
            ("/ac/1", ACTIVE),
            ("/ac/2", ACTIVE),
            ("/ip4/1", IP4),
            ("/ip6/1", IP6),
            ("/dev/eth", WIRED),
            ("/dev/wgq", DEVICE),
            ("/ip4/2", IP4),
        ] {
            assert!(keys.contains(&(key.0.to_owned(), key.1)), "{key:?}");
        }
        assert!(!keys.contains(&("/dev/wg".to_owned(), WIRED)));
    }

    #[test]
    fn derive_primary_and_tunnels() {
        let state = derive(&cache());
        assert!(state.available);
        assert_eq!(state.status(), Status::Online);
        let primary = state.primary.as_ref().unwrap();
        assert_eq!(primary.conn.name, "Home");
        assert_eq!(primary.conn.iface, "eth0");
        assert_eq!(primary.conn.ip4, ["192.0.2.10/24"]);
        assert_eq!(primary.ip6, ["2001:db8::10/64"]);
        assert_eq!(primary.gateway, "192.0.2.1");
        assert_eq!(primary.dns, ["192.0.2.53", "2001:db8::53"]);
        assert_eq!(primary.link, Link::Wired { speed: 1000 });
        let others: Vec<_> = state.others.iter().map(|c| (c.name.as_str(), c.managed)).collect();
        assert_eq!(others, [("Tunnel", true), ("wg1", false)]);
        let tunnels: Vec<_> = state.tunnels().map(|c| c.iface.as_str()).collect();
        assert_eq!(tunnels, ["wg0", "wg1"]);
        assert_eq!(state.others[1].ip4, ["10.0.0.2/32"]);
    }

    #[test]
    fn tunnel_down_or_missing_nm() {
        let mut cache = cache();
        let wgq = cache.get_mut(&("/dev/wgq".to_owned(), DEVICE)).unwrap();
        wgq.insert("InterfaceFlags".into(), 0u32.to_variant());
        assert_eq!(derive(&cache).tunnels().count(), 1);
        assert_eq!(derive(&Cache::new()), NetState::default());
    }

    #[test]
    fn status_mapping() {
        let status = |state, connectivity| NetState { state, connectivity, ..Default::default() }.status();
        assert_eq!(status(20, 1), Status::Offline);
        assert_eq!(status(40, 0), Status::Connecting);
        assert_eq!(status(60, 3), Status::Limited);
        assert_eq!(status(70, 2), Status::Limited);
        assert_eq!(status(70, 0), Status::Online);
        assert_eq!(status(70, 4), Status::Online);
    }
}
