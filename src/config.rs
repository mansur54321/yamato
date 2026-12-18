//! Optional user settings in `~/.config/yamato/config.toml`, one table per feature.
//! `reload()` re-reads the file and notifies subscribers so settings apply live
//! without restarting the shell.

use std::cell::{Cell, RefCell};

use gtk::glib;
use serde::de::DeserializeOwned;

use crate::util::Subscribers;

thread_local! {
    static TABLE: RefCell<Option<toml::Table>> = const { RefCell::new(None) };
    static GEN: Cell<u64> = const { Cell::new(0) };
    static CHANGED: Subscribers<()> = Subscribers::default();
}

/// Monotonic counter incremented on every `reload()`, for zero-cost cache checks.
pub fn generation() -> u64 {
    GEN.with(Cell::get)
}

fn load() -> toml::Table {
    let path = crate::util::config_dir().join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => text.parse().unwrap_or_else(|e| {
            log::warn!("{}: {e}", path.display());
            toml::Table::new()
        }),
        Err(_) => toml::Table::new(),
    }
}

/// Re-reads `config.toml` from disk and notifies every live subscriber.
pub fn reload() {
    let fresh = load();
    TABLE.with(|cell| *cell.borrow_mut() = Some(fresh));
    GEN.with(|g| g.set(g.get().wrapping_add(1)));
    CHANGED.with(|subs| subs.emit(&()));
}

/// Runs `f` whenever `reload()` is called. Return `ControlFlow::Break` to unsubscribe.
pub fn connect_changed(f: impl Fn() -> glib::ControlFlow + 'static) {
    CHANGED.with(|subs| subs.add(move |_| f()));
}

/// `[name]` read from disk now, for a worker thread: the cached table above is
/// per thread and only the main thread's is reloaded.
pub fn section_fresh<T: DeserializeOwned + Default>(name: &str) -> T {
    match load().get(name) {
        Some(value) => value.clone().try_into().unwrap_or_default(),
        None => T::default(),
    }
}

/// Reads table `[name]`. A missing or invalid table yields `T::default()`; put
/// `#[serde(default)]` on `T` so a partially filled table keeps the other defaults.
pub fn section<T: DeserializeOwned + Default>(name: &str) -> T {
    TABLE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let table = slot.get_or_insert_with(load);
        match table.get(name) {
            Some(value) => value.clone().try_into().unwrap_or_else(|e| {
                log::warn!("config.toml [{name}]: {e}");
                T::default()
            }),
            None => T::default(),
        }
    })
}
