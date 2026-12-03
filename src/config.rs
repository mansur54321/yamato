//! Optional user settings in `~/.config/yamato/config.toml`, one table per feature.

use std::cell::OnceCell;

use serde::de::DeserializeOwned;

thread_local! {
    static TABLE: OnceCell<toml::Table> = const { OnceCell::new() };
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

/// Reads table `[name]`. A missing or invalid table yields `T::default()`; put
/// `#[serde(default)]` on `T` so a partially filled table keeps the other defaults.
pub fn section<T: DeserializeOwned + Default>(name: &str) -> T {
    TABLE.with(|cell| match cell.get_or_init(load).get(name) {
        Some(value) => value.clone().try_into().unwrap_or_else(|e| {
            log::warn!("config.toml [{name}]: {e}");
            T::default()
        }),
        None => T::default(),
    })
}
