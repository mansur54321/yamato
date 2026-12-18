//! The tray service: a StatusNotifierHost that follows the watcher's item list,
//! whichever process serves the watcher (yamato itself when it may own the name).

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use super::item::{Item, TIMEOUT_MS};
use super::watcher;
use crate::util::{self, Subscribers};

pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub struct Tray {
    host_name: String,
    session: OnceCell<Session>,
    /// Unique name of the watcher's current owner.
    watcher_owner: RefCell<Option<String>>,
    watching: Cell<bool>,
    items: RefCell<Vec<Rc<Item>>>,
    changed: Subscribers<[Rc<Item>]>,
}

struct Session {
    bus: gio::DBusConnection,
    _signals: [gio::SignalSubscription; 2],
}

impl Tray {
    pub fn new() -> Rc<Self> {
        let tray = Rc::new(Tray {
            host_name: format!("org.kde.StatusNotifierHost-{}", std::process::id()),
            session: OnceCell::new(),
            watcher_owner: RefCell::new(None),
            watching: Cell::new(false),
            items: RefCell::default(),
            changed: Subscribers::default(),
        });
        let weak = Rc::downgrade(&tray);
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| match bus {
            Ok(bus) => {
                if let Some(tray) = weak.upgrade() {
                    tray.attach(bus);
                }
            }
            Err(e) => log::warn!("tray: no session bus: {e}"),
        });
        tray
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn items(&self) -> Vec<Rc<Item>> {
        self.items.borrow().clone()
    }

    /// Who serves the watcher: "yamato", "external" or "none".
    pub fn watcher_role(&self) -> &'static str {
        let me = self.session.get().and_then(|s| s.bus.unique_name());
        match (self.watcher_owner.borrow().as_deref(), me) {
            (None, _) => "none",
            (Some(owner), Some(me)) if owner == me.as_str() => "yamato",
            (Some(_), _) => "external",
        }
    }

    /// Calls `f` with the current items now and after every change.
    pub fn subscribe(&self, f: impl Fn(&[Rc<Item>]) -> glib::ControlFlow + 'static) {
        if f(&self.items()).is_break() {
            return;
        }
        self.changed.add(f);
    }

    fn attach(self: &Rc<Self>, bus: gio::DBusConnection) {
        if util::may_own_bus_names() {
            watcher::start(&bus);
        }
        let signals = [("StatusNotifierItemRegistered", true), ("StatusNotifierItemUnregistered", false)].map(
            |(member, registered)| {
                let weak = Rc::downgrade(self);
                bus.subscribe_to_signal(
                    Some(WATCHER),
                    Some(WATCHER),
                    Some(member),
                    Some(WATCHER_PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        let address = signal.parameters.try_child_value(0);
                        let (Some(tray), Some(address)) = (weak.upgrade(), address.as_ref().and_then(|a| a.str()))
                        else {
                            return;
                        };
                        if registered {
                            tray.add(address);
                        } else {
                            tray.remove(address);
                        }
                    },
                )
            },
        );
        if self.session.set(Session { bus: bus.clone(), _signals: signals }).is_err() {
            return;
        }
        // The watcher is followed once the host name is settled either way, so that
        // RegisterStatusNotifierHost names a host that exists.
        let (acquired, lost) = (Rc::downgrade(self), Rc::downgrade(self));
        // The session bus may disappear at logout. Only this gio variant
        // accepts the null connection delivered with name-lost in that case.
        gio::bus_own_name(
            gio::BusType::Session,
            &self.host_name,
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            move |_, _| {
                if let Some(tray) = acquired.upgrade() {
                    tray.watch_watcher();
                }
            },
            move |conn, name| {
                log::warn!("tray: could not own {name}");
                if conn.is_some() && let Some(tray) = lost.upgrade() {
                    tray.watch_watcher();
                }
            },
        );
    }

    fn bus(&self) -> Option<&gio::DBusConnection> {
        self.session.get().map(|s| &s.bus)
    }

    fn watch_watcher(self: &Rc<Self>) {
        let Some(bus) = self.bus() else {
            return;
        };
        if self.watching.replace(true) {
            return;
        }
        let (appeared, vanished) = (Rc::downgrade(self), Rc::downgrade(self));
        crate::dbus::watch_service(
            bus,
            WATCHER,
            move |bus, _, owner| {
                if let Some(tray) = appeared.upgrade() {
                    tray.watcher_appeared(&bus, owner);
                }
            },
            move |_, _| {
                if let Some(tray) = vanished.upgrade() {
                    log::debug!("tray: no StatusNotifierWatcher on the bus");
                    tray.watcher_owner.replace(None);
                    tray.set_items(&[]);
                }
            },
        );
    }

    /// Registers as a host with the new watcher and takes its item list.
    fn watcher_appeared(self: &Rc<Self>, bus: &gio::DBusConnection, owner: &str) {
        log::debug!("tray: StatusNotifierWatcher served by {owner}");
        self.watcher_owner.replace(Some(owner.to_owned()));
        bus.call(
            Some(owner),
            WATCHER_PATH,
            WATCHER,
            "RegisterStatusNotifierHost",
            Some(&(self.host_name.as_str(),).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            |reply| {
                if let Err(e) = reply {
                    log::warn!("tray: RegisterStatusNotifierHost: {e}");
                }
            },
        );
        let (weak, asked) = (Rc::downgrade(self), owner.to_owned());
        bus.call(
            Some(owner),
            WATCHER_PATH,
            PROPERTIES,
            "Get",
            Some(&(WATCHER, "RegisteredStatusNotifierItems").to_variant()),
            glib::VariantTy::new("(v)").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(tray) = weak.upgrade() else {
                    return;
                };
                // The watcher changed hands while this was out: its list is stale.
                if tray.watcher_owner.borrow().as_deref() != Some(asked.as_str()) {
                    return;
                }
                match reply {
                    Ok(reply) => {
                        let items = reply.child_value(0).as_variant().and_then(|v| v.get::<Vec<String>>());
                        tray.set_items(&items.unwrap_or_default());
                    }
                    Err(e) => log::warn!("tray: RegisteredStatusNotifierItems: {e}"),
                }
            },
        );
    }

    /// Replaces the item list, keeping the items that are still there.
    fn set_items(&self, addresses: &[String]) {
        let Some(bus) = self.bus() else {
            return;
        };
        let old = self.items.take();
        let mut items: Vec<Rc<Item>> = Vec::new();
        for address in addresses {
            if items.iter().any(|i| &i.address == address) {
                continue;
            }
            match old.iter().find(|i| &i.address == address) {
                Some(item) => items.push(item.clone()),
                None => items.extend(new_item(bus, address)),
            }
        }
        self.items.replace(items);
        self.emit();
    }

    fn add(&self, address: &str) {
        if let Some(item) = self.items.borrow().iter().find(|i| i.address == address) {
            item.fetch_all();
            return;
        }
        if let Some(bus) = self.bus()
            && let Some(item) = new_item(bus, address)
        {
            self.items.borrow_mut().push(item);
            self.emit();
        }
    }

    fn remove(&self, address: &str) {
        let before = self.items.borrow().len();
        self.items.borrow_mut().retain(|i| i.address != address);
        if self.items.borrow().len() != before {
            self.emit();
        }
    }

    fn emit(&self) {
        let items = self.items();
        self.changed.emit(&items);
    }
}

fn new_item(bus: &gio::DBusConnection, address: &str) -> Option<Rc<Item>> {
    let item = Item::new(bus, address);
    if item.is_none() {
        log::debug!("tray: ignoring the malformed item address {address:?}");
    }
    item
}
