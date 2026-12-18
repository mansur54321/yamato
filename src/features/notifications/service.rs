//! The notification store: what the server accepted, newest first, and the events
//! the popups, the centre and the bar indicator follow.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Local};
use gtk::{gio, glib, prelude::*};

use super::icon::{self, Icon, IconState, Source};
use super::{markup, server};
use crate::app::Shell;
use crate::util::Subscribers;

/// History length; beyond it the oldest entry is closed with reason 4.
const HISTORY_CAP: usize = 100;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

/// `NotificationClosed` reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
    /// Dropped by the server itself: pushed out of the full history.
    Undefined = 4,
}

pub enum Body {
    Markup(String),
    Plain(String),
}

impl Body {
    pub fn from_client(text: &str) -> Body {
        let markup = markup::sanitize(text);
        if markup::is_valid(&markup) {
            Body::Markup(markup)
        } else {
            log::debug!("notification body rejected by Pango, shown as plain text");
            Body::Plain(markup::plain(text))
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Body::Markup(s) | Body::Plain(s) => s.trim().is_empty(),
        }
    }
}

/// A parsed `Notify` call.
pub struct Request {
    pub app_name: String,
    pub replaces_id: u32,
    pub summary: String,
    pub body: Body,
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    pub category: String,
    pub value: Option<i32>,
    pub transient: bool,
    pub resident: bool,
    pub sync_tag: Option<String>,
    pub timeout: i32,
    pub icons: Vec<Source>,
}

pub struct Notification {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: Body,
    /// (key, label); "default" is what a click on the card does and has no button.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    pub category: String,
    pub value: Option<i32>,
    pub transient: bool,
    pub resident: bool,
    pub sync_tag: Option<String>,
    pub timeout: i32,
    pub time: DateTime<Local>,
    pub unread: Cell<bool>,
    pub icon: RefCell<IconState>,
    /// Disk PNG persisted by `store.rs`; lets closed views drop GPU/CPU textures
    /// and reload them lazily without re-encoding.
    pub saved_icon: RefCell<Option<PathBuf>>,
}

impl Notification {
    fn new(id: u32, req: Request, unread: bool) -> (Self, Vec<Source>) {
        let n = Notification {
            id,
            app_name: req.app_name,
            summary: req.summary,
            body: req.body,
            actions: req.actions,
            urgency: req.urgency,
            category: req.category,
            value: req.value,
            unread: Cell::new(unread && !req.transient),
            transient: req.transient,
            resident: req.resident,
            sync_tag: req.sync_tag,
            timeout: req.timeout,
            time: Local::now(),
            icon: RefCell::new(IconState::Pending),
            saved_icon: RefCell::new(None),
        };
        (n, req.icons)
    }

    pub fn critical(&self) -> bool {
        self.urgency == Urgency::Critical
    }

    pub fn has_default(&self) -> bool {
        self.actions.iter().any(|(key, _)| key == "default")
    }

    /// How long the popup stays; `None` until the user dismisses it.
    pub fn expiry(&self) -> Option<Duration> {
        expiry(self.timeout, self.critical())
    }
}

/// Critical notifications never expire (the spec says they should wait for the
/// user); a timeout of 0 means never, a negative one the server's default.
fn expiry(timeout: i32, critical: bool) -> Option<Duration> {
    match timeout {
        _ if critical => None,
        0 => None,
        t if t < 0 => Some(DEFAULT_TIMEOUT),
        t => Some(Duration::from_millis(t as u64)),
    }
}

pub enum Event {
    Added(Rc<Notification>),
    /// Same id, new content (replaces_id or a synchronous tag).
    Replaced(Rc<Notification>),
    Removed(u32),
    Icon(Rc<Notification>),
    Read,
    Panel(bool),
}

pub struct Notifications {
    shell: Shell,
    list: RefCell<Vec<Rc<Notification>>>,
    next_id: Cell<u32>,
    owned: Cell<bool>,
    conn: RefCell<Option<gio::DBusConnection>>,
    panel_open: Cell<bool>,
    events: Subscribers<Event>,
}

impl Notifications {
    pub fn new(shell: &Shell) -> Rc<Self> {
        Rc::new(Self {
            shell: shell.clone(),
            list: RefCell::default(),
            next_id: Cell::new(1),
            owned: Cell::new(false),
            conn: RefCell::default(),
            panel_open: Cell::new(false),
            events: Subscribers::default(),
        })
    }

    pub fn subscribe(&self, f: impl Fn(&Event) -> glib::ControlFlow + 'static) {
        self.events.add(f);
    }

    pub fn get(&self, id: u32) -> Option<Rc<Notification>> {
        self.list.borrow().iter().find(|n| n.id == id).cloned()
    }

    /// Everything the centre lists, newest first (transient ones never get there).
    pub fn history(&self) -> Vec<Rc<Notification>> {
        self.list.borrow().iter().filter(|n| !n.transient).cloned().collect()
    }

    pub fn unread(&self) -> usize {
        self.list.borrow().iter().filter(|n| n.unread.get()).count()
    }

    pub fn set_owned(&self, owned: bool) {
        self.owned.set(owned);
    }

    pub fn set_connection(&self, conn: gio::DBusConnection) {
        *self.conn.borrow_mut() = Some(conn);
    }

    /// Popups need the bus name, stay away while locked or while the centre is
    /// open, and only critical ones break through do-not-disturb.
    pub fn wants_popup(&self, n: &Notification) -> bool {
        self.owned.get()
            && !self.panel_open.get()
            && !self.shell.locked()
            && (n.critical() || !self.shell.dnd())
    }

    pub fn set_panel_open(&self, open: bool) {
        if self.panel_open.replace(open) == open {
            return;
        }
        if open {
            self.mark_all_read();
        }
        self.events.emit(&Event::Panel(open));
    }

    pub fn mark_all_read(&self) {
        let mut changed = false;
        for n in self.list.borrow().iter() {
            changed |= n.unread.replace(false);
        }
        if changed {
            self.events.emit(&Event::Read);
        }
    }

    /// Handles `Notify`: `reply` gets the id before any signal or event goes out.
    pub fn notify(self: &Rc<Self>, req: Request, reply: impl FnOnce(u32)) {
        let taken = taken_id(&self.list.borrow(), req.replaces_id, &req.app_name, req.sync_tag.as_deref());
        let id = match taken {
            Some(id) => id,
            None if req.replaces_id != 0 => req.replaces_id,
            None => free_id(&self.next_id, &self.list.borrow()),
        };
        reply(id);
        let (n, icons) = Notification::new(id, req, !self.panel_open.get());
        let n = Rc::new(n);
        let old = self.take(id);
        log::debug!("notification {id} from {:?} ({:?}){}", n.app_name, n.urgency, if old.is_some() { ", replacing" } else { "" });
        if n.transient && !self.wants_popup(&n) {
            self.signal("NotificationClosed", (id, Reason::Expired as u32));
            if old.is_some() {
                self.events.emit(&Event::Removed(id));
            }
            return;
        }
        icon::resolve(self, &n, icons);
        self.list.borrow_mut().insert(0, n.clone());
        self.trim_history();
        self.events.emit(&if old.is_some() { Event::Replaced(n) } else { Event::Added(n) });
    }

    /// Appends an entry from the saved history (oldest last); no popup, no event.
    /// Saved PNG files stay deferred on disk until a history view opens.
    pub(super) fn restore(self: &Rc<Self>, req: Request, time: DateTime<Local>, unread: bool) {
        let id = free_id(&self.next_id, &self.list.borrow());
        let (mut n, mut icons) = Notification::new(id, req, unread);
        n.time = time;
        let n = Rc::new(n);
        if icons.len() == 1 && matches!(icons[0], Source::File(_)) {
            if let Some(Source::File(path)) = icons.pop() {
                icon::defer(&n, path);
            }
        } else {
            icon::resolve(self, &n, icons);
        }
        self.list.borrow_mut().push(n);
    }

    /// Decodes deferred history icons when the notification centre opens.
    pub fn ensure_icons(self: &Rc<Self>) {
        let history = self.history();
        for n in history {
            if matches!(*n.icon.borrow(), IconState::Deferred(_)) {
                icon::hydrate(self, &n);
            }
        }
    }

    /// Drops decoded textures for notifications whose PNG is already saved on disk.
    pub fn release_cached_icons(&self) {
        for n in self.list.borrow().iter() {
            if let Some(path) = n.saved_icon.borrow().clone() {
                let mut state = n.icon.borrow_mut();
                if matches!(*state, IconState::Ready(Some(Icon::Texture(_)))) {
                    *state = IconState::Deferred(path);
                }
            }
        }
    }

    /// Removes a notification for good and tells its client why.
    pub fn close(&self, id: u32, reason: Reason) -> bool {
        if self.take(id).is_none() {
            return false;
        }
        self.signal("NotificationClosed", (id, reason as u32));
        self.events.emit(&Event::Removed(id));
        true
    }

    pub fn dismiss(&self, id: u32) {
        self.close(id, Reason::Dismissed);
    }

    pub fn clear(&self) {
        for n in self.history() {
            self.close(n.id, Reason::Dismissed);
        }
    }

    /// Runs an action. Resident notifications stay in the history afterwards.
    pub fn invoke(&self, id: u32, key: &str) {
        let Some(n) = self.get(id) else { return };
        if !n.actions.iter().any(|(k, _)| k == key) {
            return;
        }
        self.signal("ActionInvoked", (id, key));
        if !n.resident {
            self.close(id, Reason::Dismissed);
        } else if n.unread.replace(false) {
            self.events.emit(&Event::Read);
        }
    }

    /// Sends an inline reply (`NotificationReplied` signal) for messengers that
    /// advertise the `"inline-reply"` action.
    pub fn reply(&self, id: u32, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let Some(n) = self.get(id) else { return };
        if !n.actions.iter().any(|(k, _)| k == "inline-reply") {
            return;
        }
        self.signal("NotificationReplied", (id, text));
        if !n.resident {
            self.close(id, Reason::Dismissed);
        } else if n.unread.replace(false) {
            self.events.emit(&Event::Read);
        }
    }

    pub(super) fn set_icon(&self, n: &Rc<Notification>, icon: Option<Icon>) {
        let current = self.get(n.id).is_some_and(|c| Rc::ptr_eq(&c, n));
        if current {
            *n.icon.borrow_mut() = IconState::Ready(icon);
            self.events.emit(&Event::Icon(n.clone()));
        }
    }

    pub fn status(&self) -> String {
        let server = match (crate::util::may_own_bus_names(), self.owned.get()) {
            (false, _) => "off (test mode without a private bus)",
            (true, true) => "owned",
            (true, false) => "not owned",
        };
        format!(
            "history {}, unread {}, dnd {}, server {server}",
            self.history().len(),
            self.unread(),
            if self.shell.dnd() { "on" } else { "off" },
        )
    }

    fn take(&self, id: u32) -> Option<Rc<Notification>> {
        let mut list = self.list.borrow_mut();
        let pos = list.iter().position(|n| n.id == id)?;
        Some(list.remove(pos))
    }

    fn trim_history(&self) {
        loop {
            let oldest = {
                let list = self.list.borrow();
                if list.iter().filter(|n| !n.transient).count() <= HISTORY_CAP {
                    return;
                }
                list.iter().rev().find(|n| !n.transient).map(|n| n.id)
            };
            match oldest {
                Some(id) => self.close(id, Reason::Undefined),
                None => return,
            };
        }
    }

    fn signal(&self, name: &str, args: impl ToVariant) {
        if let Some(conn) = self.conn.borrow().as_ref()
            && let Err(e) = conn.emit_signal(None, server::PATH, server::INTERFACE, name, Some(&args.to_variant()))
        {
            log::debug!("{name}: {e}");
        }
    }
}

/// The id a request takes over: its `replaces_id` when that one is still around,
/// otherwise the same app's notification with the same synchronous tag.
fn taken_id(list: &[Rc<Notification>], replaces_id: u32, app: &str, tag: Option<&str>) -> Option<u32> {
    if replaces_id != 0 && list.iter().any(|n| n.id == replaces_id) {
        return Some(replaces_id);
    }
    let tag = tag?;
    list.iter()
        .find(|n| n.app_name == app && n.sync_tag.as_deref() == Some(tag))
        .map(|n| n.id)
}

/// The next unused id; ids start at 1 and skip 0 when they wrap.
fn free_id(next: &Cell<u32>, list: &[Rc<Notification>]) -> u32 {
    loop {
        let id = next.get();
        next.set(id.checked_add(1).unwrap_or(1));
        if !list.iter().any(|n| n.id == id) {
            return id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, app: &str, tag: Option<&str>) -> Rc<Notification> {
        let req = Request {
            app_name: app.into(),
            replaces_id: 0,
            summary: String::new(),
            body: Body::Plain(String::new()),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            category: String::new(),
            value: None,
            transient: false,
            resident: false,
            sync_tag: tag.map(Into::into),
            timeout: -1,
            icons: Vec::new(),
        };
        Rc::new(Notification::new(id, req, true).0)
    }

    #[test]
    fn replacement_rules() {
        let list = [entry(3, "vol", Some("volume")), entry(2, "mail", None)];
        assert_eq!(taken_id(&list, 2, "x", None), Some(2));
        assert_eq!(taken_id(&list, 9, "vol", Some("volume")), Some(3));
        assert_eq!(taken_id(&list, 0, "other", Some("volume")), None);
        assert_eq!(taken_id(&list, 9, "mail", None), None);
        assert_eq!(taken_id(&list, 0, "vol", Some("brightness")), None);
    }

    #[test]
    fn ids_skip_zero_and_used() {
        let list = [entry(1, "a", None), entry(2, "a", None)];
        let next = Cell::new(1);
        assert_eq!(free_id(&next, &list), 3);
        assert_eq!(free_id(&next, &list), 4);
        next.set(u32::MAX);
        assert_eq!(free_id(&next, &list), u32::MAX);
        assert_eq!(free_id(&next, &list), 3);
    }

    #[test]
    fn timeouts() {
        assert_eq!(expiry(-1, false), Some(DEFAULT_TIMEOUT));
        assert_eq!(expiry(0, false), None);
        assert_eq!(expiry(2000, false), Some(Duration::from_secs(2)));
        assert_eq!(expiry(-1, true), None);
        assert_eq!(expiry(2000, true), None);
    }
}
