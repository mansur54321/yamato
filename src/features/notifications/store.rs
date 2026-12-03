//! The history on disk, so it outlives a restart of the shell: state/notifications.json
//! plus the decoded icons as PNGs next to it. Restored entries lose their actions,
//! since the clients that would answer them are gone.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Local};
use gtk::{glib, prelude::*};
use serde::{Deserialize, Serialize};

use super::icon::{Icon, IconState, Source};
use super::service::{Body, Event, Notification, Notifications, Request, Urgency};
use crate::util;

/// Saves are batched: a burst of notifications or a "clear" writes the file once.
const SAVE_DELAY: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize)]
struct Saved {
    app: String,
    summary: String,
    body: String,
    #[serde(default)]
    markup: bool,
    urgency: u8,
    #[serde(default)]
    category: String,
    time: DateTime<Local>,
    unread: bool,
    /// A theme icon name, or the PNG this entry's picture was saved as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

fn file() -> PathBuf {
    util::state_dir().join("notifications.json")
}

fn icon_dir() -> PathBuf {
    util::state_dir().join("notification-icons")
}

/// Puts the saved history back (before the popups and the centre look at it), then
/// keeps the file in step with every change.
pub fn attach(service: &Rc<Notifications>) {
    // The nested test shell shares the state directory with the real one.
    if util::is_test() {
        return;
    }
    restore(service);
    let pending = Rc::new(std::cell::Cell::new(false));
    let weak = Rc::downgrade(service);
    service.subscribe(move |event| {
        if matches!(event, Event::Panel(_)) {
            return glib::ControlFlow::Continue;
        }
        let Some(service) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !pending.replace(true) {
            let (weak, pending) = (Rc::downgrade(&service), pending.clone());
            glib::timeout_add_local_once(SAVE_DELAY, move || {
                pending.set(false);
                if let Some(service) = weak.upgrade() {
                    save(&service);
                }
            });
        }
        glib::ControlFlow::Continue
    });
}

fn restore(service: &Rc<Notifications>) {
    let saved: Vec<Saved> = match std::fs::read(file()) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(saved) => saved,
            Err(e) => {
                log::warn!("notifications: {}: {e}", file().display());
                return;
            }
        },
        Err(_) => return,
    };
    let count = saved.len();
    for s in saved {
        let icons = match s.icon {
            Some(icon) if icon.starts_with('/') => vec![Source::File(PathBuf::from(icon))],
            Some(icon) => vec![Source::Name(icon)],
            None => Vec::new(),
        };
        let req = Request {
            app_name: s.app,
            replaces_id: 0,
            summary: s.summary,
            body: if s.markup { Body::Markup(s.body) } else { Body::Plain(s.body) },
            actions: Vec::new(),
            urgency: match s.urgency {
                0 => Urgency::Low,
                2 => Urgency::Critical,
                _ => Urgency::Normal,
            },
            category: s.category,
            value: None,
            transient: false,
            resident: false,
            sync_tag: None,
            timeout: -1,
            icons,
        };
        service.restore(req, s.time, s.unread);
    }
    log::info!("notifications: restored {count}");
}

fn save(service: &Notifications) {
    let dir = icon_dir();
    let mut kept = HashSet::new();
    let saved: Vec<Saved> = service.history().iter().map(|n| to_saved(n, &dir, &mut kept)).collect();
    let path = file();
    let result = serde_json::to_vec(&saved).map_err(std::io::Error::other).and_then(|json| {
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir_all(util::state_dir())?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    });
    if let Err(e) = result {
        log::warn!("notifications: saving {}: {e}", path.display());
    }
    // Pictures of entries that are gone.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if !kept.contains(&entry.path()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn to_saved(n: &Notification, dir: &Path, kept: &mut HashSet<PathBuf>) -> Saved {
    let (body, markup) = match &n.body {
        Body::Markup(s) => (s.clone(), true),
        Body::Plain(s) => (s.clone(), false),
    };
    let icon = match &*n.icon.borrow() {
        IconState::Ready(Some(Icon::Name(name))) => Some(name.clone()),
        IconState::Ready(Some(Icon::Texture(texture))) => {
            let path = dir.join(format!("{:016x}.png", key(n)));
            let written = path.exists()
                || std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, texture.save_to_png_bytes())).is_ok();
            written.then(|| {
                kept.insert(path.clone());
                path.to_string_lossy().into_owned()
            })
        }
        _ => None,
    };
    Saved {
        app: n.app_name.clone(),
        summary: n.summary.clone(),
        body,
        markup,
        urgency: match n.urgency {
            Urgency::Low => 0,
            Urgency::Normal => 1,
            Urgency::Critical => 2,
        },
        category: n.category.clone(),
        time: n.time,
        unread: n.unread.get(),
        icon,
    }
}

/// Names an entry's picture by what survives a restore, so it is written once.
fn key(n: &Notification) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (n.time.timestamp_millis(), &n.app_name, &n.summary).hash(&mut h);
    h.finish()
}
