//! What the overlay remembers between sessions, in
//! `~/.local/state/yamato/overlay.json`: the widgets on screen, where each sits,
//! which are pinned, and the tabs and the image scale.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::util;

/// Card position and content size in pixels; a zero size is the natural one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Stays on screen when the overlay is closed.
    pub pinned: bool,
    /// While pinned and closed, clicks go through to the window below.
    pub clickthrough: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Widgets switched on in the taskbar.
    pub open: Vec<String>,
    pub widgets: BTreeMap<String, Place>,
    pub resources_tab: u32,
    pub mixer_tab: u32,
    pub image_scale: f64,
}

/// quickshell ii's defaults (its `Persistent` overlay states).
fn defaults() -> BTreeMap<String, Place> {
    let place = |x, y, width, height, clickthrough| Place { x, y, width, height, pinned: false, clickthrough };
    [
        ("crosshair", place(827.0, 441.0, 250.0, 100.0, true)),
        ("floatingImage", place(1650.0, 390.0, 0.0, 0.0, false)),
        ("fpsLimiter", place(1570.0, 615.0, 280.0, 80.0, false)),
        ("recorder", place(80.0, 80.0, 350.0, 130.0, false)),
        ("resources", place(1500.0, 770.0, 350.0, 200.0, true)),
        ("volumeMixer", place(80.0, 280.0, 350.0, 380.0, false)),
        ("notes", place(1400.0, 42.0, 460.0, 330.0, true)),
    ]
    .into_iter()
    .map(|(id, p)| (id.to_owned(), p))
    .collect()
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: ["crosshair", "recorder", "volumeMixer", "resources"].map(str::to_owned).to_vec(),
            widgets: defaults(),
            resources_tab: 0,
            mixer_tab: 0,
            image_scale: 0.5,
        }
    }
}

fn path() -> PathBuf {
    util::state_dir().join("overlay.json")
}

impl State {
    /// The saved state and the widgets that had no saved place.
    pub fn load() -> (Self, Vec<String>) {
        let saved = std::fs::read_to_string(path()).ok().and_then(|text| match serde_json::from_str::<State>(&text) {
            Ok(state) => Some(state),
            Err(e) => {
                log::warn!("overlay: {}: {e}", path().display());
                None
            }
        });
        let Some(mut state) = saved else {
            return (Self::default(), defaults().into_keys().collect());
        };
        let mut fresh = Vec::new();
        for (id, place) in defaults() {
            state.widgets.entry(id.clone()).or_insert_with(|| {
                fresh.push(id);
                place
            });
        }
        state.image_scale = state.image_scale.clamp(0.1, 5.0);
        (state, fresh)
    }

    pub fn save(&self) {
        let path = path();
        let result = std::fs::create_dir_all(util::state_dir())
            .and_then(|_| util::write_atomic(&path, serde_json::to_string_pretty(self).unwrap_or_default().as_bytes()));
        if let Err(e) = result {
            log::warn!("overlay: {}: {e}", path.display());
        }
    }

    pub fn place(&self, id: &str) -> Place {
        self.widgets.get(id).copied().unwrap_or_default()
    }

    /// A preset from a wide display can put every restored card in the
    /// same corner. Adapt only oversized or off-screen cards, in memory.
    pub fn on_screen(&self, id: &str, width: f64, height: f64) -> Place {
        let mut p = self.place(id);
        let outside = |q: Place| q.x + q.width > width || q.y + q.height > height;
        if !outside(p) && !(p.width > width * 0.55 && self.open.iter().any(|k| outside(self.place(k)))) {
            return p;
        }
        if matches!(id, "recorder" | "resources" | "volumeMixer") {
            p.width = p.width.min((width * 0.40).max(340.));
            p.height = p.height.min(match id {
                "recorder" => 130.,
                "resources" => 200.,
                _ => (height - 245.).max(380.),
            });
            p.x = if id == "volumeMixer" { width - p.width - 56. } else { 22. };
            p.y = if id == "resources" { height - p.height - 88. } else { 143. };
        }
        p
    }

    pub fn place_mut(&mut self, id: &str) -> &mut Place {
        self.widgets.entry(id.to_owned()).or_default()
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.open.iter().any(|o| o == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_cards_leave_the_saved_positions_intact() {
        let mut state = State::default();
        state.place_mut("recorder").width = 1038.;
        state.place_mut("volumeMixer").y = 490.;
        let large = state.clone();
        let record = state.on_screen("recorder", 1280., 720.);
        let mixer = state.on_screen("volumeMixer", 1280., 720.);
        let graph = state.on_screen("resources", 1280., 720.);
        assert!(record.x + record.width + 40. < mixer.x);
        assert!(record.y + record.height + 80. < graph.y);
        assert_eq!(state.on_screen("recorder", 2560., 1080.), large.place("recorder"));
        assert_eq!(state, large);
    }

    #[test]
    fn partial_state_keeps_defaults_for_the_rest() {
        let state: State = serde_json::from_str(r#"{"open":["notes"],"widgets":{"notes":{"x":5,"pinned":true}}}"#).unwrap();
        assert_eq!(state.open, ["notes"]);
        let notes = state.place("notes");
        assert_eq!((notes.x, notes.width, notes.pinned), (5.0, 0.0, true));
        assert_eq!(state.mixer_tab, 0);
    }
}
