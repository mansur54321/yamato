//! One StatusNotifierItem: its properties, read again as the item announces
//! changes, and the calls that clicks send to it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime};

use gtk::{gdk, gio, glib, prelude::*};

use crate::util::Subscribers;

const ITEM: &str = "org.kde.StatusNotifierItem";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const TIMEOUT_MS: i32 = 5_000;
/// Bigger pixmaps are skipped: nothing drawn at 16 px needs them.
const MAX_PIXMAP: i32 = 1024;
/// Downscale oversized SNI pixmaps on ingestion (covers 16 px @ 3x HiDPI cleanly)
/// so multi-megabyte Electron/Telegram buffers never stay pinned in RAM.
const MAX_STORED_PIXMAP: i32 = 48;
/// The properties the tray uses; changes to the others are not read.
const USED: [&str; 11] = [
    "Id",
    "Title",
    "Status",
    "IconName",
    "IconPixmap",
    "AttentionIconName",
    "AttentionIconPixmap",
    "IconThemePath",
    "ToolTip",
    "ItemIsMenu",
    "Menu",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    Passive,
    #[default]
    Active,
    NeedsAttention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixmap {
    pub width: i32,
    pub height: i32,
    /// ARGB32 in network byte order, `width * 4` bytes per row.
    pub argb: glib::Bytes,
    pub premultiplied: bool,
}

/// A pixmap's index in its list and the width and height it is drawn at.
type DrawKey = (usize, i32, i32);

/// One icon's pixmaps and the textures drawn from them so far. Every bar gets a
/// clone of the same props, so they share the textures; new pixmaps start afresh.
#[derive(Clone, Debug, Default)]
pub struct Pixmaps {
    pub list: Vec<Pixmap>,
    drawn: Rc<RefCell<Vec<(DrawKey, gdk::Texture)>>>,
}

impl PartialEq for Pixmaps {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list
    }
}

impl Pixmaps {
    fn new(list: Vec<Pixmap>) -> Self {
        Pixmaps { list, drawn: Rc::default() }
    }

    /// The texture to draw at `size` px, made by the first bar that asks.
    pub fn texture(&self, size: i32) -> Option<gdk::Texture> {
        let key = draw_key(&self.list, size)?;
        if let Some((_, texture)) = self.drawn.borrow().iter().find(|(k, _)| *k == key) {
            return Some(texture.clone());
        }
        let (index, width, height) = key;
        let texture = texture(&self.list[index], width, height);
        self.drawn.borrow_mut().push((key, texture.clone()));
        Some(texture)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Props {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub icon_name: String,
    pub icon_pixmap: Pixmaps,
    pub attention_icon_name: String,
    pub attention_pixmap: Pixmaps,
    pub icon_theme_path: String,
    pub tooltip_title: String,
    pub tooltip_text: String,
    pub item_is_menu: bool,
    pub menu: Option<String>,
}

impl Props {
    /// The icon to draw: the attention variant while the item asks for attention.
    pub fn icon(&self) -> (&str, &Pixmaps) {
        let attention = !self.attention_icon_name.is_empty() || !self.attention_pixmap.list.is_empty();
        if self.status == Status::NeedsAttention && attention {
            (&self.attention_icon_name, &self.attention_pixmap)
        } else {
            (&self.icon_name, &self.icon_pixmap)
        }
    }

    /// Takes one property's value; values of unused properties are dropped.
    fn apply(&mut self, name: &str, value: &glib::Variant) {
        let text = || value.str().unwrap_or_default().to_owned();
        match name {
            "Id" => self.id = text(),
            "Title" => self.title = text(),
            "Status" => {
                self.status = match value.str() {
                    Some("Passive") => Status::Passive,
                    Some("NeedsAttention") => Status::NeedsAttention,
                    _ => Status::Active,
                }
            }
            "IconName" => self.icon_name = text(),
            "IconPixmap" => self.icon_pixmap = Pixmaps::new(parse_pixmaps(value)),
            "AttentionIconName" => self.attention_icon_name = text(),
            "AttentionIconPixmap" => self.attention_pixmap = Pixmaps::new(parse_pixmaps(value)),
            "IconThemePath" => self.icon_theme_path = text(),
            "ToolTip" => (self.tooltip_title, self.tooltip_text) = parse_tooltip(value).unwrap_or_default(),
            "ItemIsMenu" => self.item_is_menu = value.get::<bool>().unwrap_or(false),
            "Menu" => {
                let path = text();
                let none = matches!(path.as_str(), "" | "/" | "/NO_DBUSMENU");
                // GLib drops calls to a malformed path without ever answering them.
                self.menu = (!none && glib::Variant::is_object_path(&path)).then_some(path);
            }
            _ => {}
        }
    }

    pub fn tooltip(&self) -> String {
        let title = [&self.tooltip_title, &self.title, &self.id]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default();
        match (title.is_empty(), self.tooltip_text.is_empty()) {
            (_, true) => title,
            (true, false) => self.tooltip_text.clone(),
            (false, false) => format!("{title}\n{}", self.tooltip_text),
        }
    }
}

pub struct Item {
    /// The watcher's entry, e.g. `:1.42/StatusNotifierItem`.
    pub address: String,
    pub service: String,
    pub path: String,
    bus: gio::DBusConnection,
    props: RefCell<Option<Props>>,
    fetching: Cell<bool>,
    stale: Cell<bool>,
    /// Properties for the next round of Gets, and whether a round is out.
    wanted: RefCell<Vec<&'static str>>,
    reading: Cell<bool>,
    /// Reads again after a failed first one: how many so far, and the next.
    attempts: Cell<u32>,
    retry: RefCell<Option<glib::SourceId>>,
    /// The icon theme of the item's IconThemePath, that path, its mtime, and last stat time.
    theme: RefCell<Option<(String, Option<SystemTime>, Instant, gtk::IconTheme)>>,
    changed: Subscribers<Props>,
    _signal: gio::SignalSubscription,
}

impl Item {
    pub fn new(bus: &gio::DBusConnection, address: &str) -> Option<Rc<Self>> {
        let (service, path) = parse_address(address)?;
        let item = Rc::new_cyclic(|weak: &Weak<Item>| {
            let weak = weak.clone();
            // Any interface: PropertiesChanged comes on the properties interface.
            let signal = bus.subscribe_to_signal(
                Some(service.as_str()),
                None,
                None,
                Some(path.as_str()),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if let Some(item) = weak.upgrade() {
                        item.signal(signal.interface_name, signal.signal_name, signal.parameters);
                    }
                },
            );
            Item {
                address: address.to_owned(),
                service,
                path,
                bus: bus.clone(),
                props: RefCell::new(None),
                fetching: Cell::new(false),
                stale: Cell::new(false),
                wanted: RefCell::default(),
                reading: Cell::new(false),
                attempts: Cell::new(0),
                retry: RefCell::new(None),
                theme: RefCell::new(None),
                changed: Subscribers::default(),
                _signal: signal,
            }
        });
        item.fetch_all();
        Some(item)
    }

    pub fn bus(&self) -> &gio::DBusConnection {
        &self.bus
    }

    /// None until the first read has answered.
    pub fn props(&self) -> Option<Props> {
        self.props.borrow().clone()
    }

    /// Calls `f` now if the properties are known, then on every change.
    pub fn subscribe(&self, f: impl Fn(&Props) -> glib::ControlFlow + 'static) {
        if let Some(props) = self.props()
            && f(&props).is_break()
        {
            return;
        }
        self.changed.add(f);
    }

    /// The icon theme of the item's own icon path, kept while the path stays. The
    /// path is not added to the display's theme: it would stay there for good, and
    /// every path added makes all icons load again.
    pub fn icon_theme(&self, path: &str) -> Option<gtk::IconTheme> {
        let mut theme = self.theme.borrow_mut();
        if path.is_empty() {
            *theme = None;
            return None;
        }
        let now = Instant::now();
        if let Some((current, seen, checked, own)) = theme.as_mut()
            && current == path
        {
            if now.duration_since(*checked) >= Duration::from_millis(500) {
                *checked = now;
                let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                if *seen != modified {
                    *seen = modified;
                    own.set_search_path(&[Path::new(path)]);
                }
            }
            return Some(own.clone());
        }
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let own = gtk::IconTheme::new();
        own.set_search_path(&[Path::new(path)]);
        // GTK's built-in icons would shadow the user's theme, which is asked next.
        own.set_resource_path(&[]);
        *theme = Some((path.to_owned(), modified, now, own.clone()));
        Some(own)
    }

    /// Brings the props up to date after a signal from the item: with the values it
    /// carries, and by reading again the properties it names.
    fn signal(self: &Rc<Self>, interface: &str, name: &str, params: &glib::Variant) {
        let Some(change) = route(interface, name, params) else {
            return;
        };
        // Until a first read has answered, every sign of life reads everything.
        if change.all || self.props.borrow().is_none() {
            return self.fetch_all();
        }
        self.update(&change.values);
        self.fetch(&change.read);
    }

    /// Takes new values for some properties, with one emit for all of them.
    fn update(&self, values: &[(&'static str, glib::Variant)]) {
        if values.is_empty() {
            return;
        }
        let changed = {
            let mut props = self.props.borrow_mut();
            let Some(props) = props.as_mut() else {
                return;
            };
            let before = props.clone();
            for (name, value) in values {
                props.apply(name, value);
            }
            (*props != before).then(|| props.clone())
        };
        if let Some(props) = changed {
            self.changed.emit(&props);
        }
    }

    /// Reads `names` again, a Get each, and emits once all have answered. Names
    /// asked for while a round is out wait for the next round.
    fn fetch(self: &Rc<Self>, names: &[&'static str]) {
        {
            let mut wanted = self.wanted.borrow_mut();
            for &name in names {
                if !wanted.contains(&name) {
                    wanted.push(name);
                }
            }
        }
        if self.reading.get() || self.wanted.borrow().is_empty() {
            return;
        }
        let names = self.wanted.take();
        self.reading.set(true);
        // Answers still out, and whether one of them changed a property.
        let round = Rc::new(Cell::new((names.len(), false)));
        for &name in &names {
            let (weak, round) = (Rc::downgrade(self), round.clone());
            self.bus.call(
                Some(self.service.as_str()),
                &self.path,
                PROPERTIES,
                "Get",
                Some(&(ITEM, name).to_variant()),
                glib::VariantTy::new("(v)").ok(),
                gio::DBusCallFlags::NONE,
                TIMEOUT_MS,
                gio::Cancellable::NONE,
                move |reply| {
                    let Some(item) = weak.upgrade() else {
                        return;
                    };
                    let value = match reply {
                        Ok(reply) => reply.child_value(0).as_variant(),
                        // Ayatana items have no pixmaps, say: the old value stays.
                        Err(e) => {
                            log::debug!("tray: {}: {name}: {e}", item.address);
                            None
                        }
                    };
                    // Taken as it comes: a value carried by a signal that arrives
                    // after this answer is newer and must not be overwritten later.
                    let (left, mut changed) = round.get();
                    if let Some(value) = value
                        && let Some(props) = item.props.borrow_mut().as_mut()
                    {
                        let before = props.clone();
                        props.apply(name, &value);
                        changed |= *props != before;
                    }
                    round.set((left - 1, changed));
                    if left > 1 {
                        return;
                    }
                    item.reading.set(false);
                    if changed && let Some(props) = item.props() {
                        item.changed.emit(&props);
                    }
                    item.fetch(&[]);
                },
            );
        }
    }

    /// Reads every property: at first, and for changes that may touch any of them.
    pub(super) fn fetch_all(self: &Rc<Self>) {
        if self.fetching.replace(true) {
            self.stale.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        self.bus.call(
            Some(self.service.as_str()),
            &self.path,
            PROPERTIES,
            "GetAll",
            Some(&(ITEM,).to_variant()),
            glib::VariantTy::new("(a{sv})").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(item) = weak.upgrade() else {
                    return;
                };
                item.fetching.set(false);
                match reply {
                    Ok(reply) => {
                        item.attempts.set(0);
                        if let Some(retry) = item.retry.take() {
                            retry.remove();
                        }
                        let map: HashMap<String, glib::Variant> = reply.child_value(0).get().unwrap_or_default();
                        let props = parse_props(&map);
                        if item.props.borrow().as_ref() != Some(&props) {
                            item.props.replace(Some(props.clone()));
                            item.changed.emit(&props);
                        }
                    }
                    // Not shown until a read answers, so it is tried again.
                    Err(e) if item.props.borrow().is_none() => {
                        if item.attempts.get() == 0 {
                            log::warn!("tray: {}: {e}", item.address);
                        } else {
                            log::debug!("tray: {}: {e}", item.address);
                        }
                        item.schedule_retry();
                    }
                    Err(e) if retired(&e) => {
                        // Electron may drop its tray object but keep the bus name.
                        item.update(&[("Status", "Passive".to_variant())]);
                        item.schedule_retry();
                    }
                    Err(e) => log::debug!("tray: {}: {e}", item.address),
                }
                if item.stale.replace(false) {
                    item.fetch_all();
                }
            },
        );
    }

    fn schedule_retry(self: &Rc<Self>) {
        if self.retry.borrow().is_some() {
            return;
        }
        let attempt = self.attempts.get();
        let Some(delay) = retry_delay(attempt) else {
            return;
        };
        self.attempts.set(attempt + 1);
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(delay, move || {
            let Some(item) = weak.upgrade() else {
                return;
            };
            item.retry.take();
            // A read already out (sent on a signal) stands for this one: if it
            // fails, it schedules the next try.
            if !item.fetching.get() {
                item.fetch_all();
            }
        });
        *self.retry.borrow_mut() = Some(id);
    }

    /// `on_error` runs when the item refuses (many only offer their menu).
    pub fn activate(&self, x: i32, y: i32, on_error: impl FnOnce() + 'static) {
        self.call("Activate", (x, y).to_variant(), on_error);
    }

    pub fn secondary_activate(&self, x: i32, y: i32) {
        self.call("SecondaryActivate", (x, y).to_variant(), || ());
    }

    pub fn context_menu(self: &Rc<Self>, x: i32, y: i32) {
        let weak = Rc::downgrade(self);
        self.call("ContextMenu", (x, y).to_variant(), move || {
            if let Some(item) = weak.upgrade() {
                item.fetch_all();
            }
        });
    }

    /// Positive is down, as in GTK and libappindicator.
    pub fn scroll(&self, delta: i32) {
        self.call("Scroll", (delta, "vertical").to_variant(), || ());
    }

    fn call(&self, method: &'static str, args: glib::Variant, on_error: impl FnOnce() + 'static) {
        let address = self.address.clone();
        super::act(&self.bus, &self.service, &self.path, ITEM, method, args, move |reply| {
            if let Err(e) = reply {
                log::debug!("tray: {address}: {method}: {e}");
                on_error();
            }
        });
    }
}

fn retired(e: &glib::Error) -> bool {
    e.matches(gio::DBusError::UnknownObject)
        || (e.matches(gio::DBusError::Failed) && e.message().ends_with("Method is no longer available"))
}

/// What a signal from an item changed.
#[derive(Debug, Default, PartialEq)]
struct Change {
    /// New values that came with the signal.
    values: Vec<(&'static str, glib::Variant)>,
    /// Properties to read again.
    read: Vec<&'static str>,
    /// Everything is read again.
    all: bool,
}

/// Sorts out a signal from the item's object; None if it is not about the item.
fn route(interface: &str, name: &str, params: &glib::Variant) -> Option<Change> {
    let arg = |i| params.try_child_value(i);
    let read = |names: &[&'static str]| Change { read: names.to_vec(), ..Change::default() };
    // NewStatus and NewIconThemePath carry the new value (and old apps nothing).
    let carried = |name| match arg(0).filter(|v| v.str().is_some()) {
        Some(value) => Change { values: vec![(name, value)], ..Change::default() },
        None => read(&[name]),
    };
    let change = match (interface, name) {
        (PROPERTIES, "PropertiesChanged") => {
            if arg(0)?.str()? != ITEM {
                return None;
            }
            let values: HashMap<String, glib::Variant> = arg(1).and_then(|v| v.get()).unwrap_or_default();
            let invalidated = arg(2);
            let invalidated = invalidated.as_ref().and_then(|v| v.array_iter_str().ok());
            Change {
                values: values.into_iter().filter_map(|(k, v)| Some((property(&k)?, v))).collect(),
                read: invalidated.into_iter().flatten().filter_map(property).collect(),
                all: false,
            }
        }
        (ITEM, "NewStatus") => carried("Status"),
        (ITEM, "NewIconThemePath") => carried("IconThemePath"),
        (ITEM, "NewTitle") => read(&["Title"]),
        (ITEM, "NewIcon") => read(&["IconName", "IconPixmap"]),
        (ITEM, "NewAttentionIcon") => read(&["AttentionIconName", "AttentionIconPixmap"]),
        (ITEM, "NewToolTip") => read(&["ToolTip"]),
        // Overlays are not drawn.
        (ITEM, "NewOverlayIcon") => Change::default(),
        // NewMenu, and whatever else an app announces.
        (ITEM, _) if name.starts_with("New") => Change { all: true, ..Change::default() },
        (ITEM, _) => Change::default(),
        _ => return None,
    };
    Some(change)
}

/// The name of a property the tray uses, as kept in the read queue.
fn property(name: &str) -> Option<&'static str> {
    USED.into_iter().find(|p| *p == name)
}

/// 2, 8, then 30 s before reading again an item whose first read failed; after
/// that it waits for a signal.
fn retry_delay(attempt: u32) -> Option<Duration> {
    [2, 8, 30].get(attempt as usize).map(|&s| Duration::from_secs(s))
}

/// Splits a watcher entry (`bus.name/object/path`, `:1.23/object/path` or a bare
/// bus name) into the item's bus name and object path.
pub fn parse_address(address: &str) -> Option<(String, String)> {
    let (service, path) = match address.find('/') {
        Some(i) => address.split_at(i),
        None => (address, "/StatusNotifierItem"),
    };
    (gio::dbus_is_name(service) && glib::Variant::is_object_path(path)).then(|| (service.to_owned(), path.to_owned()))
}

fn parse_props(map: &HashMap<String, glib::Variant>) -> Props {
    let mut props = Props::default();
    for (name, value) in map {
        props.apply(name, value);
    }
    props
}

fn parse_pixmaps(value: &glib::Variant) -> Vec<Pixmap> {
    if value.type_().as_str() != "a(iiay)" {
        return Vec::new();
    }
    value
        .iter()
        .filter_map(|v| {
            let (width, height) = (v.child_value(0).get::<i32>()?, v.child_value(1).get::<i32>()?);
            let argb = v.child_value(2).data_as_bytes();
            let sane = (1..=MAX_PIXMAP).contains(&width) && (1..=MAX_PIXMAP).contains(&height);
            if !sane || argb.len() < (width * height * 4) as usize {
                return None;
            }
            let raw = Pixmap { width, height, argb, premultiplied: false };
            let longest = width.max(height);
            if longest > MAX_STORED_PIXMAP {
                let dw = (width * MAX_STORED_PIXMAP / longest).max(1);
                let dh = (height * MAX_STORED_PIXMAP / longest).max(1);
                let small = downscale(&raw, dw as usize, dh as usize);
                Some(Pixmap {
                    width: dw,
                    height: dh,
                    argb: glib::Bytes::from_owned(small),
                    premultiplied: true,
                })
            } else {
                Some(raw)
            }
        })
        .collect()
}

/// `(icon name, icon pixmaps, title, description)`; the icon is not used.
fn parse_tooltip(value: &glib::Variant) -> Option<(String, String)> {
    if value.type_().as_str() != "(sa(iiay)ss)" {
        return None;
    }
    let title = value.child_value(2).str()?.trim().to_owned();
    let text = plain_text(value.child_value(3).str()?);
    Some((title, text))
}

/// Tooltip descriptions may carry a little HTML; the bar shows plain text.
fn plain_text(markup: &str) -> String {
    let mut out = String::new();
    let mut rest = markup;
    while let Some(start) = rest.find('<')
        && let Some(len) = rest[start..].find('>')
    {
        out.push_str(&rest[..start]);
        let tag = rest[start + 1..start + len].trim_end_matches('/').trim();
        if tag.eq_ignore_ascii_case("br") {
            out.push('\n');
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// The pixmap to draw at `size` px: the smallest at least that big, else the biggest.
fn select_pixmap(pixmaps: &[Pixmap], size: i32) -> Option<&Pixmap> {
    let side = |p: &&Pixmap| p.width.min(p.height);
    pixmaps
        .iter()
        .filter(|p| side(p) >= size)
        .min_by_key(side)
        .or_else(|| pixmaps.iter().max_by_key(side))
}

/// What `size` px draws: the pixmap's index and the size it is drawn at. Also the
/// texture cache key, so sizes that come out the same share one texture.
fn draw_key(pixmaps: &[Pixmap], size: i32) -> Option<DrawKey> {
    let p = select_pixmap(pixmaps, size)?;
    let index = pixmaps.iter().position(|q| std::ptr::eq(q, p))?;
    let longest = p.width.max(p.height);
    if longest <= size {
        return Some((index, p.width, p.height));
    }
    Some((index, (p.width * size / longest).max(1), (p.height * size / longest).max(1)))
}

fn texture(p: &Pixmap, width: i32, height: i32) -> gdk::Texture {
    if (width, height) == (p.width, p.height) {
        let stride = p.width as usize * 4;
        let fmt = if p.premultiplied {
            gdk::MemoryFormat::A8r8g8b8Premultiplied
        } else {
            gdk::MemoryFormat::A8r8g8b8
        };
        let texture = gdk::MemoryTexture::new(p.width, p.height, fmt, &p.argb, stride);
        return texture.upcast();
    }
    // GTK would sample a much bigger image with a plain linear filter, which
    // aliases; an area average keeps thin strokes.
    let data = downscale(p, width as usize, height as usize);
    let bytes = glib::Bytes::from_owned(data);
    let texture = gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::A8r8g8b8Premultiplied,
        &bytes,
        width as usize * 4,
    );
    texture.upcast()
}

/// Box filter from ARGB32 (straight or already premultiplied) to premultiplied ARGB32
/// (premultiplied so transparent pixels add no colour).
fn downscale(p: &Pixmap, width: usize, height: usize) -> Vec<u8> {
    let (src_w, src_h) = (p.width as usize, p.height as usize);
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let rows = y * src_h / height..((y + 1) * src_h).div_ceil(height);
        for x in 0..width {
            let cols = x * src_w / width..((x + 1) * src_w).div_ceil(width);
            let mut sum = [0u32; 4];
            for sy in rows.clone() {
                for sx in cols.clone() {
                    let px = &p.argb[(sy * src_w + sx) * 4..][..4];
                    let alpha = u32::from(px[0]);
                    sum[0] += alpha;
                    if p.premultiplied {
                        for c in 1..4 {
                            sum[c] += u32::from(px[c]);
                        }
                    } else {
                        for c in 1..4 {
                            sum[c] += u32::from(px[c]) * alpha / 255;
                        }
                    }
                }
            }
            let n = (rows.len() * cols.len()) as u32;
            out.extend(sum.map(|v| ((v + n / 2) / n) as u8));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixmap(width: i32, height: i32, argb: Vec<u8>) -> Pixmap {
        Pixmap { width, height, argb: glib::Bytes::from_owned(argb), premultiplied: false }
    }

    #[test]
    fn addresses() {
        let parse = |a: &str| parse_address(a);
        let pair = |s: &str, p: &str| Some((s.to_owned(), p.to_owned()));
        assert_eq!(parse("org.kde.StatusNotifierItem-7-1"), pair("org.kde.StatusNotifierItem-7-1", "/StatusNotifierItem"));
        assert_eq!(parse(":1.23/org/ayatana/NotificationItem/x"), pair(":1.23", "/org/ayatana/NotificationItem/x"));
        assert_eq!(parse("org.example.App/StatusNotifierItem"), pair("org.example.App", "/StatusNotifierItem"));
        assert_eq!(parse("/StatusNotifierItem"), None);
        assert_eq!(parse("not a name"), None);
        assert_eq!(parse("org.example.App/bad//path"), None);
        assert_eq!(parse(":1.5/trailing/"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn properties() {
        let menu = glib::variant::ObjectPath::try_from("/NO_DBUSMENU").unwrap();
        let tooltip = ("", Vec::<(i32, i32, Vec<u8>)>::new(), "Title", "<b>Two</b> &amp; three<br/>four");
        let map: HashMap<String, glib::Variant> = [
            ("Id", "app".to_variant()),
            ("Status", "NeedsAttention".to_variant()),
            ("IconName", "app-icon".to_variant()),
            ("AttentionIconName", "app-alert".to_variant()),
            ("IconPixmap", vec![(2, 2, vec![0u8; 16]), (4, 4, vec![0u8; 3])].to_variant()),
            ("ToolTip", tooltip.to_variant()),
            ("ItemIsMenu", true.to_variant()),
            ("Menu", menu.to_variant()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let props = parse_props(&map);
        assert_eq!(props.status, Status::NeedsAttention);
        assert_eq!(props.icon().0, "app-alert");
        assert_eq!(props.icon_pixmap.list.len(), 1, "the pixmap with too few bytes is dropped");
        assert_eq!(props.tooltip(), "Title\nTwo & three\nfour");
        assert!(props.item_is_menu);
        assert_eq!(props.menu, None);
    }

    #[test]
    fn a_slow_tray_app_keeps_its_icon() {
        use gio::DBusError::*;
        assert!(!retired(&glib::Error::new(NoReply, "Timed out")));
        assert!(!retired(&glib::Error::new(Failed, "Busy")));
        assert!(retired(&glib::Error::new(Failed, "Method is no longer available")));
        assert!(retired(&glib::Error::new(UnknownObject, "Missing tray item")));
    }

    #[test]
    fn routing() {
        let none = ().to_variant();
        let read = |names: &[&'static str]| Some(Change { read: names.to_vec(), ..Change::default() });
        assert_eq!(route(ITEM, "NewToolTip", &none), read(&["ToolTip"]));
        assert_eq!(route(ITEM, "NewIcon", &none), read(&["IconName", "IconPixmap"]));
        let passive = Change { values: vec![("Status", "Passive".to_variant())], ..Change::default() };
        assert_eq!(route(ITEM, "NewStatus", &("Passive",).to_variant()), Some(passive));
        assert_eq!(route(ITEM, "NewStatus", &none), read(&["Status"]), "no value in the signal: read it");
        assert_eq!(route(ITEM, "NewOverlayIcon", &none), Some(Change::default()));
        assert_eq!(route(ITEM, "NewMenu", &none), Some(Change { all: true, ..Change::default() }));
        assert_eq!(route("org.example.Other", "NewIcon", &none), None);

        let values: HashMap<String, glib::Variant> =
            [("Title", "New"), ("Category", "Communications")].map(|(k, v)| (k.to_owned(), v.to_variant())).into();
        let params = (ITEM, values, vec!["IconPixmap", "WindowId"]).to_variant();
        let change = route(PROPERTIES, "PropertiesChanged", &params).unwrap();
        assert_eq!(change.values, [("Title", "New".to_variant())], "unused properties are dropped");
        assert_eq!(change.read, ["IconPixmap"]);
        let other = ("org.example.Other", HashMap::<String, glib::Variant>::new(), Vec::<String>::new());
        assert_eq!(route(PROPERTIES, "PropertiesChanged", &other.to_variant()), None);
        assert_eq!(route(PROPERTIES, "PropertiesChanged", &"malformed".to_variant()), None);
        assert_eq!(route(PROPERTIES, "PropertiesChanged", &(ITEM,).to_variant()), Some(Change::default()));

        let mut props = Props::default();
        props.apply("Status", &"NeedsAttention".to_variant());
        props.apply("IconThemePath", &"/opt/app/icons".to_variant());
        props.apply("Menu", &"/MenuBar".to_variant());
        assert_eq!((props.status, props.icon_theme_path.as_str()), (Status::NeedsAttention, "/opt/app/icons"));
        assert_eq!(props.menu.as_deref(), Some("/MenuBar"));
        props.apply("Menu", &"MenuBar".to_variant());
        assert_eq!(props.menu, None, "not an object path");
    }

    #[test]
    fn retry_schedule() {
        let secs: Vec<_> = (0..5).map(|n| retry_delay(n).map(|d| d.as_secs())).collect();
        assert_eq!(secs, [Some(2), Some(8), Some(30), None, None]);
    }

    #[test]
    fn cache_key() {
        let set: Vec<Pixmap> = [16, 32, 64].map(|s| pixmap(s, s, vec![0; (s * s * 4) as usize])).into();
        assert_eq!(draw_key(&set, 16), Some((0, 16, 16)));
        assert_eq!(draw_key(&set, 20), Some((1, 20, 20)), "scaled down from 32 px");
        assert_eq!(draw_key(&set, 128), Some((2, 64, 64)), "the biggest, as it is");
        let one = [pixmap(22, 22, vec![0; 22 * 22 * 4])];
        assert_eq!(draw_key(&one, 24), Some((0, 22, 22)));
        assert_eq!(draw_key(&one, 32), draw_key(&one, 24), "one texture for both sizes");
        let wide = [pixmap(64, 32, vec![0; 64 * 32 * 4])];
        assert_eq!(draw_key(&wide, 16), Some((0, 16, 8)));
        assert_eq!(draw_key(&[], 16), None);
    }

    #[test]
    fn pixmap_choice() {
        let set: Vec<Pixmap> = [16, 32, 64].map(|s| pixmap(s, s, vec![0; (s * s * 4) as usize])).into();
        let pick = |size| select_pixmap(&set, size).map(|p| p.width);
        assert_eq!(pick(16), Some(16));
        assert_eq!(pick(20), Some(32));
        assert_eq!(pick(128), Some(64));
        assert_eq!(select_pixmap(&[], 16).map(|p| p.width), None);
    }

    #[test]
    fn area_average() {
        // Opaque red, transparent green, opaque blue, transparent white.
        let src = pixmap(2, 2, vec![255, 255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 255, 0, 255, 255, 255]);
        assert_eq!(downscale(&src, 1, 1), [128, 64, 0, 64]);
        let flat = pixmap(4, 4, [255, 10, 20, 30].repeat(16));
        assert_eq!(downscale(&flat, 2, 2), [255, 10, 20, 30].repeat(4));
    }
}
