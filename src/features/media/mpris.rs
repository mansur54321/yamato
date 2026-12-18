//! MPRIS client on the session bus: players are discovered through ListNames and
//! NameOwnerChanged and mirrored from PropertiesChanged and Seeked, never polled.
//! The position is extrapolated locally from the last report while playing.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use gtk::{gio, glib, prelude::*};

use crate::util::{self, Subscribers};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const VLC: &str = "org.mpris.MediaPlayer2.vlc";
const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const NO_TRACK: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const TIMEOUT_MS: i32 = 3000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl Status {
    fn parse(s: &str) -> Self {
        match s {
            "Playing" => Status::Playing,
            "Paused" => Status::Paused,
            _ => Status::Stopped,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub bus_name: String,
    pub identity: String,
    pub desktop_entry: String,
    pub status: Status,
    pub trackid: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub length_us: i64,
    pub rate: f64,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub shuffle: Option<bool>,
    pub loop_status: Option<String>,
    owner: String,
    pid: Option<u32>,
    position_us: i64,
    synced_at: i64,
    stamp: u64,
}

impl Player {
    fn new(bus_name: &str, owner: &str, stamp: u64) -> Self {
        Self {
            bus_name: bus_name.to_owned(),
            owner: owner.to_owned(),
            rate: 1.0,
            stamp,
            ..Default::default()
        }
    }

    /// Identity, else the desktop entry, else the bus name suffix.
    pub fn name(&self) -> &str {
        [self.identity.as_str(), self.desktop_entry.as_str()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| self.bus_name.strip_prefix(PREFIX).unwrap_or(&self.bus_name))
    }

    /// Position in µs at monotonic time `now`.
    pub fn position_at(&self, now: i64) -> i64 {
        let mut pos = self.position_us;
        if self.status == Status::Playing && self.synced_at > 0 {
            pos += ((now - self.synced_at).max(0) as f64 * self.rate) as i64;
        }
        if self.length_us > 0 {
            pos = pos.min(self.length_us);
        }
        pos.max(0)
    }

    pub fn position(&self) -> i64 {
        self.position_at(glib::monotonic_time())
    }

    /// Whether the player has reported a position (Position or Seeked) yet.
    pub fn position_known(&self) -> bool {
        self.synced_at > 0
    }

    fn set_position(&mut self, pos: i64, now: i64) {
        self.position_us = pos;
        self.synced_at = now;
    }

    /// Folds the elapsed time into the stored position before status or rate change.
    /// An unknown position stays unknown rather than counting up from 0.
    fn freeze(&mut self, now: i64) {
        if self.position_known() {
            self.set_position(self.position_at(now), now);
        }
    }
}

fn as_i64(v: &glib::Variant) -> Option<i64> {
    v.get::<i64>()
        .or_else(|| v.get::<u64>().map(|n| n as i64))
        .or_else(|| v.get::<i32>().map(i64::from))
        .or_else(|| v.get::<u32>().map(i64::from))
        .or_else(|| v.get::<f64>().map(|n| n as i64))
}

fn as_text(v: &glib::Variant) -> String {
    v.get::<Vec<String>>()
        .map(|list| list.join(", "))
        .or_else(|| v.str().map(str::to_owned))
        .unwrap_or_default()
}

/// Applies `Metadata`; returns whether the track changed.
fn apply_metadata(player: &mut Player, meta: &glib::Variant, now: i64) -> bool {
    if meta.type_() != glib::VariantTy::VARDICT {
        return false;
    }
    let dict = glib::VariantDict::new(Some(meta));
    let text = |key: &str| dict.lookup_value(key, None).map(|v| as_text(&v)).unwrap_or_default();
    let trackid = dict
        .lookup_value("mpris:trackid", None)
        .and_then(|v| v.str().map(str::to_owned));
    let title = text("xesam:title");
    let changed = trackid != player.trackid || title != player.title;
    player.trackid = trackid;
    player.title = title;
    player.artist = text("xesam:artist");
    player.album = text("xesam:album");
    player.art_url = text("mpris:artUrl");
    player.length_us = dict
        .lookup_value("mpris:length", None)
        .and_then(|v| as_i64(&v))
        .unwrap_or(0);
    // A new track starts at 0, but the first Metadata of a newly found player may
    // come mid-track: its position stays unknown until the player reports one.
    if changed && player.position_known() {
        player.set_position(0, now);
    }
    changed
}

/// Applies an `a{sv}` of Player properties. `stamp` marks the player as the most
/// recent one if it starts playing. Returns whether Position should be re-read.
fn apply(player: &mut Player, props: &glib::Variant, now: i64, stamp: u64) -> bool {
    let mut reread = false;
    let mut position = None;
    for entry in props.iter() {
        let key = entry.child_value(0);
        let (Some(key), Some(value)) = (key.str(), entry.child_value(1).as_variant()) else {
            continue;
        };
        let flag = || value.get::<bool>().unwrap_or(false);
        match key {
            "PlaybackStatus" => {
                let status = Status::parse(value.str().unwrap_or_default());
                if status != player.status {
                    player.freeze(now);
                    player.status = status;
                    if status == Status::Playing {
                        player.stamp = stamp;
                    }
                    reread = true;
                }
            }
            "Metadata" => reread |= apply_metadata(player, &value, now),
            "Rate" => {
                if let Some(rate) = value.get::<f64>() {
                    player.freeze(now);
                    player.rate = rate.max(0.0);
                }
            }
            // Applied after the loop, so a Metadata entry later in the dict does not
            // reset it.
            "Position" => position = as_i64(&value),
            "CanGoNext" => player.can_next = flag(),
            "CanGoPrevious" => player.can_prev = flag(),
            "CanSeek" => player.can_seek = flag(),
            "CanPlay" => player.can_play = flag(),
            "CanPause" => player.can_pause = flag(),
            "Shuffle" => player.shuffle = value.get::<bool>(),
            "LoopStatus" => player.loop_status = value.str().map(str::to_owned),
            _ => {}
        }
    }
    if let Some(pos) = position {
        player.set_position(pos, now);
    }
    reread
}

/// The player the UI shows: the most recently started one while something plays,
/// unless the user picked another one after that; otherwise the current one.
pub fn choose_active(players: &[Player], current: Option<&str>) -> Option<String> {
    let current = current.and_then(|c| players.iter().find(|p| p.bus_name == c));
    let playing = players
        .iter()
        .filter(|p| p.status == Status::Playing)
        .max_by_key(|p| p.stamp);
    let pick = match (playing, current) {
        (Some(p), Some(c)) if c.stamp > p.stamp => c,
        (Some(p), _) => p,
        (None, Some(c)) => c,
        (None, None) => players.iter().max_by_key(|p| p.stamp)?,
    };
    Some(pick.bus_name.clone())
}

/// Media players on the session bus (a `Shell` service).
pub struct Media {
    me: Weak<Media>,
    bus: OnceCell<gio::DBusConnection>,
    signals: RefCell<Vec<gio::SignalSubscription>>,
    players: RefCell<Vec<Player>>,
    active: RefCell<Option<String>>,
    counter: Cell<u64>,
    changed: Subscribers<Media>,
    /// In tests on the host bus the players are the user's own: watch, never control.
    read_only: bool,
}

impl Media {
    pub fn new() -> Rc<Self> {
        let media = Rc::new_cyclic(|me| Media {
            me: me.clone(),
            bus: OnceCell::new(),
            signals: RefCell::new(Vec::new()),
            players: RefCell::new(Vec::new()),
            active: RefCell::new(None),
            counter: Cell::new(0),
            changed: Subscribers::default(),
            read_only: !util::may_own_bus_names(),
        });
        let weak = media.me.clone();
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            match (weak.upgrade(), bus) {
                (Some(media), Ok(bus)) => media.start(bus),
                (_, Err(e)) => log::warn!("mpris: no session bus: {e}"),
                _ => {}
            }
        });
        media
    }

    pub fn connect_changed(&self, f: impl Fn(&Media) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    pub fn players(&self) -> Vec<Player> {
        let mut list = self.players.borrow().clone();
        hide_vlc_alias(&mut list, self.active.borrow().as_deref());
        list
    }

    pub fn active(&self) -> Option<Player> {
        let active = self.active.borrow();
        let name = active.as_deref()?;
        self.players.borrow().iter().find(|p| p.bus_name == name).cloned()
    }

    /// Makes `bus_name` the active player (a click on its chip).
    pub fn select(&self, bus_name: &str) {
        let stamp = self.next_stamp();
        let found = match self.players.borrow_mut().iter_mut().find(|p| p.bus_name == bus_name) {
            Some(p) => {
                p.stamp = stamp;
                true
            }
            None => false,
        };
        if found {
            *self.active.borrow_mut() = Some(bus_name.to_owned());
            self.changed.emit(self);
        }
    }

    pub fn play_pause(&self) {
        if let Some(p) = self.active()
            && (if p.status == Status::Playing { p.can_pause } else { p.can_play })
        {
            self.send(&p, "PlayPause", None);
        }
    }

    pub fn next(&self) {
        if let Some(p) = self.active().filter(|p| p.can_next) {
            self.send(&p, "Next", None);
        }
    }

    pub fn previous(&self) {
        if let Some(p) = self.active().filter(|p| p.can_prev) {
            self.send(&p, "Previous", None);
        }
    }

    /// Focuses / raises the active player window (if it implements MPRIS Raise).
    pub fn raise(&self) {
        if let Some(p) = self.active() {
            if self.read_only {
                return;
            }
            self.call(&p.owner, ROOT_IFACE, "Raise", None, None, |_| {});
        }
    }

    pub fn toggle_shuffle(&self) {
        if let Some(p) = self.active()
            && let Some(cur) = p.shuffle
        {
            if self.read_only {
                return;
            }
            let args = (PLAYER_IFACE, "Shuffle", (!cur).to_variant()).to_variant();
            self.call(&p.owner, PROPS_IFACE, "Set", Some(args), None, |_| {});
        }
    }

    pub fn cycle_loop(&self) {
        if let Some(p) = self.active()
            && let Some(cur) = p.loop_status.as_deref()
        {
            if self.read_only {
                return;
            }
            let next = match cur {
                "None" => "Playlist",
                "Playlist" => "Track",
                _ => "None",
            };
            let args = (PLAYER_IFACE, "LoopStatus", next.to_variant()).to_variant();
            self.call(&p.owner, PROPS_IFACE, "Set", Some(args), None, |_| {});
        }
    }

    /// Relative seek in µs.
    pub fn seek_by(&self, offset_us: i64) {
        if let Some(p) = self.active().filter(|p| p.can_seek) {
            self.send(&p, "Seek", Some((offset_us,).to_variant()));
        }
    }

    /// Absolute seek in µs: SetPosition with the track id, or a relative Seek when
    /// the player has no usable track id but a known position.
    pub fn set_position(&self, position_us: i64) {
        let Some(p) = self.active().filter(|p| p.can_seek) else {
            return;
        };
        let pos = if p.length_us > 0 { position_us.clamp(0, p.length_us) } else { position_us.max(0) };
        let track = p
            .trackid
            .as_deref()
            .filter(|t| *t != NO_TRACK)
            .and_then(|t| glib::variant::ObjectPath::try_from(t).ok());
        match track {
            Some(track) => self.send(&p, "SetPosition", Some((track, pos).to_variant())),
            None if p.position_known() => self.send(&p, "Seek", Some((pos - p.position(),).to_variant())),
            None => log::debug!("mpris: {} reports no position, not seeking", p.bus_name),
        }
    }

    fn send(&self, player: &Player, method: &'static str, args: Option<glib::Variant>) {
        if self.read_only {
            log::debug!("mpris: test mode on the host bus, not sending {method}");
            return;
        }
        log::debug!("mpris: {method} → {}", player.bus_name);
        let (weak, owner) = (self.me.clone(), player.owner.clone());
        self.call(&player.owner, PLAYER_IFACE, method, args, None, move |_| {
            // VLC may acknowledge a seek while paused without emitting Seeked.
            if matches!(method, "Seek" | "SetPosition") {
                glib::timeout_add_local_once(std::time::Duration::from_millis(95), move || {
                    if let Some(media) = weak.upgrade()
                        && media.active().is_some_and(|p| p.owner == owner)
                    {
                        media.fetch_position(&owner);
                    }
                });
            }
        });
    }

    fn next_stamp(&self) -> u64 {
        self.counter.set(self.counter.get() + 1);
        self.counter.get()
    }

    fn start(&self, bus: gio::DBusConnection) {
        let bus = self.bus.get_or_init(|| bus);
        let weak = self.me.clone();
        let owners = bus.subscribe_to_signal(
            Some(DBUS),
            Some(DBUS),
            Some("NameOwnerChanged"),
            Some(DBUS_PATH),
            Some(ROOT_IFACE),
            gio::DBusSignalFlags::MATCH_ARG0_NAMESPACE,
            move |signal| {
                if let Some(media) = weak.upgrade()
                    && let Some((name, old, new)) = signal.parameters.get::<(String, String, String)>()
                {
                    media.on_owner_changed(&name, &old, &new);
                }
            },
        );
        let weak = self.me.clone();
        let props = bus.subscribe_to_signal(
            None,
            Some(PROPS_IFACE),
            Some("PropertiesChanged"),
            Some(PATH),
            Some(PLAYER_IFACE),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some(media) = weak.upgrade() {
                    media.on_properties_changed(signal.sender_name, signal.parameters);
                }
            },
        );
        let weak = self.me.clone();
        let seeked = bus.subscribe_to_signal(
            None,
            Some(PLAYER_IFACE),
            Some("Seeked"),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some(media) = weak.upgrade()
                    && let Some((pos,)) = signal.parameters.get::<(i64,)>()
                {
                    media.on_seeked(signal.sender_name, pos);
                }
            },
        );
        *self.signals.borrow_mut() = vec![owners, props, seeked];

        let weak = self.me.clone();
        bus.call(
            Some(DBUS),
            DBUS_PATH,
            DBUS,
            "ListNames",
            None,
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(media) = weak.upgrade() else { return };
                match reply.map(|r| r.get::<(Vec<String>,)>()) {
                    Ok(Some((names,))) => {
                        for name in names.into_iter().filter(|n| n.starts_with(PREFIX)) {
                            media.resolve_owner(name);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("mpris: ListNames: {e}"),
                }
            },
        );
    }

    fn resolve_owner(&self, name: String) {
        let Some(bus) = self.bus.get() else { return };
        let weak = self.me.clone();
        bus.call(
            Some(DBUS),
            DBUS_PATH,
            DBUS,
            "GetNameOwner",
            Some(&(name.as_str(),).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                if let Some(media) = weak.upgrade()
                    && let Ok(Some((owner,))) = reply.map(|r| r.get::<(String,)>())
                {
                    media.add_player(&name, &owner);
                }
            },
        );
    }

    fn on_owner_changed(&self, name: &str, old: &str, new: &str) {
        if !name.starts_with(PREFIX) {
            return;
        }
        if !old.is_empty() {
            self.players.borrow_mut().retain(|p| p.bus_name != name);
            self.update_active();
            self.changed.emit(self);
        }
        if !new.is_empty() {
            self.add_player(name, new);
        }
    }

    fn add_player(&self, name: &str, owner: &str) {
        let stamp = self.next_stamp();
        {
            let mut players = self.players.borrow_mut();
            if players.iter().any(|p| p.bus_name == name && p.owner == owner) {
                return;
            }
            players.retain(|p| p.bus_name != name);
            players.push(Player::new(name, owner, stamp));
        }
        log::debug!("mpris: player {name}");
        if name == VLC && let Some(bus) = self.bus.get() {
            let (weak, who) = (self.me.clone(), owner.to_owned());
            bus.call(
                Some(DBUS), DBUS_PATH, DBUS, "GetConnectionUnixProcessID", Some(&(owner,).to_variant()),
                None, gio::DBusCallFlags::NONE, TIMEOUT_MS, gio::Cancellable::NONE,
                move |reply| {
                    let Some(media) = weak.upgrade() else { return };
                    if let Ok(Some((pid,))) = reply.map(|r| r.get::<(u32,)>()) {
                        if let Some(p) = media.players.borrow_mut().iter_mut().find(|p| p.bus_name == VLC && p.owner == who) {
                            p.pid = Some(pid);
                        }
                        media.changed.emit(&media);
                    }
                },
            );
        }
        self.fetch_player(owner);
        let weak = self.me.clone();
        let who = owner.to_owned();
        let args = (ROOT_IFACE,).to_variant();
        self.call(owner, PROPS_IFACE, "GetAll", Some(args), Some("(a{sv})"), move |reply| {
            if let Some(media) = weak.upgrade()
                && let Some(reply) = reply
            {
                media.apply_root(&who, &reply.child_value(0));
            }
        });
    }

    fn fetch_player(&self, owner: &str) {
        let weak = self.me.clone();
        let who = owner.to_owned();
        let args = (PLAYER_IFACE,).to_variant();
        self.call(owner, PROPS_IFACE, "GetAll", Some(args), Some("(a{sv})"), move |reply| {
            if let Some(media) = weak.upgrade()
                && let Some(reply) = reply
            {
                media.apply_props(&who, &reply.child_value(0));
            }
        });
    }

    fn fetch_position(&self, owner: &str) {
        let weak = self.me.clone();
        let who = owner.to_owned();
        let args = (PLAYER_IFACE, "Position").to_variant();
        self.call(owner, PROPS_IFACE, "Get", Some(args), Some("(v)"), move |reply| {
            let Some(media) = weak.upgrade() else { return };
            let Some(pos) = reply.and_then(|r| r.child_value(0).as_variant()).and_then(|v| as_i64(&v)) else {
                return;
            };
            let now = glib::monotonic_time();
            if let Some(p) = media.players.borrow_mut().iter_mut().find(|p| p.owner == who) {
                p.set_position(pos, now);
            }
            media.changed.emit(&media);
        });
    }

    fn apply_root(&self, owner: &str, props: &glib::Variant) {
        if props.type_() != glib::VariantTy::VARDICT {
            return;
        }
        let dict = glib::VariantDict::new(Some(props));
        let text = |key: &str| dict.lookup::<String>(key).ok().flatten().unwrap_or_default();
        let changed = if let Some(p) = self.players.borrow_mut().iter_mut().find(|p| p.owner == owner) {
            let id = text("Identity");
            let de = text("DesktopEntry");
            let diff = p.identity != id || p.desktop_entry != de;
            p.identity = id;
            p.desktop_entry = de;
            diff
        } else {
            false
        };
        if changed {
            self.changed.emit(self);
        }
    }

    fn apply_props(&self, owner: &str, props: &glib::Variant) {
        let stamp = self.next_stamp();
        let (reread, changed) = {
            let mut players = self.players.borrow_mut();
            let Some(p) = players.iter_mut().find(|p| p.owner == owner) else {
                return;
            };
            let before = p.clone();
            let reread = apply(p, props, glib::monotonic_time(), stamp);
            (reread, *p != before)
        };
        if reread {
            self.fetch_position(owner);
        }
        let prev_active = self.active.borrow().clone();
        self.update_active();
        if changed || *self.active.borrow() != prev_active {
            self.changed.emit(self);
        }
    }

    fn on_properties_changed(&self, sender: &str, params: &glib::Variant) {
        if params.type_().as_str() != "(sa{sv}as)" || !self.players.borrow().iter().any(|p| p.owner == sender) {
            return;
        }
        self.apply_props(sender, &params.child_value(1));
        if params.child_value(2).n_children() > 0 {
            self.fetch_player(sender);
        }
    }

    fn on_seeked(&self, sender: &str, pos: i64) {
        let now = glib::monotonic_time();
        let found = match self.players.borrow_mut().iter_mut().find(|p| p.owner == sender) {
            Some(p) => {
                p.set_position(pos, now);
                true
            }
            None => false,
        };
        if found {
            self.changed.emit(self);
        }
    }

    fn update_active(&self) {
        let next = choose_active(&self.players.borrow(), self.active.borrow().as_deref());
        *self.active.borrow_mut() = next;
    }

    /// GIO turns a reply that is not of `reply_type` into an error, so `done` can take
    /// it apart without checks: a player's malformed reply must not abort the shell.
    fn call(
        &self,
        dest: &str,
        iface: &str,
        method: &'static str,
        args: Option<glib::Variant>,
        reply_type: Option<&str>,
        done: impl FnOnce(Option<glib::Variant>) + 'static,
    ) {
        let Some(bus) = self.bus.get() else { return };
        bus.call(
            Some(dest),
            PATH,
            iface,
            method,
            args.as_ref(),
            reply_type.and_then(|t| glib::VariantTy::new(t).ok()),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| match reply {
                Ok(v) => done(Some(v)),
                Err(e) => {
                    log::debug!("mpris: {method}: {e}");
                    done(None);
                }
            },
        );
    }
}

// VLC can own two MPRIS names from different connections in one process.
// Keep the active name, and leave independently running instances selectable.
fn hide_vlc_alias(list: &mut Vec<Player>, active: Option<&str>) {
    let Some(pid) = list.iter().find(|p| p.bus_name == VLC).and_then(|p| p.pid) else { return };
    let instance = format!("{VLC}.instance{pid}");
    if list.iter().any(|p| p.bus_name == instance) {
        let skip = if active == Some(&instance) { VLC } else { &instance };
        list.retain(|p| p.bus_name != skip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(entries: &[(&str, glib::Variant)]) -> glib::Variant {
        let dict = glib::VariantDict::new(None);
        for (key, value) in entries {
            dict.insert_value(key, value);
        }
        dict.end()
    }

    fn player(name: &str, status: Status, stamp: u64) -> Player {
        Player { status, ..Player::new(name, ":1.1", stamp) }
    }

    #[test]
    fn vlc_keeps_active_alias_and_other_processes() {
        let mut players = vec![player(VLC, Status::Playing, 1), player(&format!("{VLC}.instance43"), Status::Playing, 2),
            player(&format!("{VLC}.instance44"), Status::Paused, 3)];
        hide_vlc_alias(&mut players, Some(VLC));
        assert_eq!(players.len(), 3);
        players[0].pid = Some(43);
        let mut alternate = players.clone();
        hide_vlc_alias(&mut players, Some(VLC));
        assert_eq!(players.len(), 2);
        assert_eq!(players[0].bus_name, VLC);
        hide_vlc_alias(&mut alternate, Some(&format!("{VLC}.instance43")));
        assert_eq!(alternate.len(), 2);
        assert_eq!(alternate[0].bus_name, format!("{VLC}.instance43"));
        assert_eq!(alternate[1].bus_name, format!("{VLC}.instance44"));
    }

    #[test]
    fn active_prefers_latest_playing_then_choice() {
        let mut list = vec![player("a", Status::Paused, 1), player("b", Status::Playing, 2)];
        assert_eq!(choose_active(&list, Some("a")).as_deref(), Some("b"));
        // The user picked the paused one after b started: keep it.
        list[0].stamp = 3;
        assert_eq!(choose_active(&list, Some("a")).as_deref(), Some("a"));
        list[1].status = Status::Paused;
        assert_eq!(choose_active(&list, Some("b")).as_deref(), Some("b"));
        assert_eq!(choose_active(&list, None).as_deref(), Some("a"));
        assert_eq!(choose_active(&[], Some("a")), None);
    }

    #[test]
    fn metadata_is_parsed_leniently() {
        let meta = props(&[
            ("mpris:trackid", glib::variant::ObjectPath::try_from("/t/1").unwrap().to_variant()),
            ("xesam:title", "Song".to_variant()),
            ("xesam:artist", vec!["A", "B"].to_variant()),
            ("mpris:length", 180_000_000u64.to_variant()),
        ]);
        let mut p = player("a", Status::Stopped, 1);
        let all = props(&[
            ("Position", 5_000_000i64.to_variant()),
            ("Metadata", meta),
            ("PlaybackStatus", "Playing".to_variant()),
            ("CanSeek", true.to_variant()),
        ]);
        assert!(apply(&mut p, &all, 1_000, 7));
        assert_eq!(p.trackid.as_deref(), Some("/t/1"));
        assert_eq!((p.title.as_str(), p.artist.as_str()), ("Song", "A, B"));
        assert_eq!(p.length_us, 180_000_000);
        assert_eq!(p.position_us, 5_000_000, "Position survives a later Metadata entry");
        assert!(p.can_seek && p.status == Status::Playing && p.stamp == 7);

        let meta = props(&[("xesam:title", "Other".to_variant()), ("xesam:artist", "C".to_variant())]);
        apply(&mut p, &props(&[("Metadata", meta)]), 2_000, 8);
        assert_eq!((p.artist.as_str(), p.trackid.as_deref(), p.position_us), ("C", None, 0));
    }

    #[test]
    fn position_extrapolates_while_playing() {
        let mut p = player("a", Status::Playing, 1);
        p.length_us = 10_000_000;
        p.set_position(1_000_000, 1_000_000);
        assert_eq!(p.position_at(3_000_000), 3_000_000);
        assert_eq!(p.position_at(60_000_000), 10_000_000, "clamped to the length");
        p.freeze(2_000_000);
        p.status = Status::Paused;
        assert_eq!(p.position_at(9_000_000), 2_000_000);
        p.freeze(5_000_000);
        p.status = Status::Playing;
        p.rate = 2.0;
        assert_eq!(p.position_at(6_000_000), 4_000_000);
    }

    #[test]
    fn position_stays_unknown_until_reported() {
        // Found mid-track by a GetAll without Position.
        let meta = props(&[("xesam:title", "Song".to_variant())]);
        let all = props(&[("Metadata", meta), ("PlaybackStatus", "Playing".to_variant())]);
        let mut p = player("a", Status::Stopped, 1);
        assert!(apply(&mut p, &all, 1_000, 2));
        assert!(!p.position_known());
        assert_eq!(p.position_at(60_000_000), 0, "no elapsed time is invented");

        apply(&mut p, &props(&[("Position", 7_000_000i64.to_variant())]), 2_000, 3);
        assert!(p.position_known());
        assert_eq!(p.position_at(3_000), 7_001_000);
        let meta = props(&[("xesam:title", "Next".to_variant())]);
        apply(&mut p, &props(&[("Metadata", meta)]), 4_000, 4);
        assert_eq!(p.position_at(5_000), 1_000, "a new track starts at 0");
    }
}
