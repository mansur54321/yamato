//! The "settings" panel: config.toml as a form. The style switches at once; the
//! rest is read by the features at startup, so Save writes config.toml (the old
//! one kept as config.toml.bak) and restarts yamato's own unit. Keys the form does
//! not know, and other tables, stay as they are.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::{glib, prelude::*};
use toml::Value;

use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

const NAME: &str = "settings";
/// Height of the form before it scrolls.
const FORM_MAX_HEIGHT: i32 = 620;

/// Bar modules `[bar] hide` can leave out, in populate_bar's order (features/mod.rs).
const BAR_MODULES: [&str; 16] = [
    "style_badge",
    "workspaces",
    "title",
    "clock",
    "next_up",
    "media",
    "weather",
    "tray",
    "resources",
    "keyboard",
    "network",
    "volume",
    "battery",
    "notifications",
    "rank",
    "sidebar",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Text,
    Int,
    Float,
    Bool,
    /// (value, label) chips, one of them on.
    Choice(&'static [(&'static str, &'static str)]),
    /// Comma-separated strings.
    Strings,
    /// Comma-separated whole numbers.
    Ints,
    /// Chips for BAR_MODULES; the ones on are hidden.
    Modules,
}

struct Field {
    section: &'static str,
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    kind: Kind,
    /// The feature's own default (its `Config::default()`), shown when the file
    /// has no value and not written while the value stays at it.
    default: Value,
}

/// The form: group titles and their fields. Defaults follow each feature's Config.
fn groups() -> Vec<(&'static str, Vec<Field>)> {
    use Kind::*;
    let f = |section, key, label, hint, kind, default: Value| Field { section, key, label, hint, kind, default };
    let text = |s: &str| Value::String(s.into());
    vec![
        (
            "外観 · APPEARANCE",
            vec![
                f("bar", "layout", "Bar layout", "", Choice(&[("", "yamato"), ("ii", "ii")]), text("")),
                f("bar", "hide", "Hidden modules", "yamato's bar only; ii's bar has its own set", Modules, Value::Array(vec![])),
            ],
        ),
        (
            "天気 · WEATHER",
            vec![
                f("weather", "name", "Place", "", Text, text("Tokyo")),
                f("weather", "lat", "Latitude", "", Float, Value::Float(35.6895)),
                f("weather", "lon", "Longitude", "", Float, Value::Float(139.6917)),
            ],
        ),
        (
            "音 · AUDIO & MEDIA",
            vec![
                f("audio", "step", "Volume step", "percent per scroll notch or key", Int, Value::Integer(2)),
                f("audio", "max_volume", "Volume limit", "percent", Int, Value::Integer(150)),
                f("media", "max_chars", "Track title width", "characters in the bar", Int, Value::Integer(40)),
            ],
        ),
        (
            "重 · OVERLAY",
            vec![
                f("overlay", "floating_image", "Floating image", "a file or an http(s) URL", Text, text("")),
                f(
                    "overlay",
                    "clickthrough_opacity",
                    "Pinned opacity",
                    "0–1: pinned widgets while the overlay is closed",
                    Float,
                    Value::Float(0.8),
                ),
                f("overlay", "darken_screen", "Darken the screen", "", Bool, Value::Boolean(true)),
                f("crosshair", "code", "Crosshair", "a Valorant crosshair code", Text, text("0;P;d;1;0l;10;0o;2;1b;0")),
            ],
        ),
        (
            "予定 · AGENDA",
            vec![
                f(
                    "agenda",
                    "rank_thresholds",
                    "Rank thresholds",
                    "completions for D, C, B, A, S, SS, SSS; seven, rising",
                    Ints,
                    Value::Array([1, 2, 3, 4, 5, 6, 8].map(Value::Integer).to_vec()),
                ),
                f(
                    "agenda",
                    "google_calendars",
                    "Google calendars",
                    "calendar IDs, comma-separated (service account only)",
                    Strings,
                    Value::Array(vec![]),
                ),
            ],
        ),
    ]
}

enum Input {
    Entry(gtk::Entry),
    Switch(gtk::Switch),
    /// (value, chip) for Choice and Modules.
    Chips(Vec<(String, gtk::ToggleButton)>),
}

struct View {
    root: gtk::Box,
    styles: gtk::FlowBox,
    inputs: Vec<(Field, Input)>,
    note: gtk::Label,
    save: gtk::Button,
}

pub fn init(shell: &Shell) {
    shell.register_panel(NAME, build);
}

fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new());
    let panel = Panel::new(shell, NAME, Placement::Center, Reveal::Fade, &view.root);

    let (opened, s) = (view.clone(), shell.clone());
    panel.connect_opened(move || {
        opened.note.set_visible(false);
        opened.fill_styles(&s);
        if let Err(e) = opened.load() {
            opened.show_note(&e, true);
        }
        opened.save.grab_focus();
    });

    let (saving, s) = (view.clone(), shell.clone());
    view.save.connect_clicked(move |_| match saving.store(&config_path()) {
        Ok(false) => saving.show_note("Nothing changed.", false),
        Ok(true) if util::is_test() => saving.show_note("Saved; test mode, not restarting.", false),
        Ok(true) => {
            if util::restart_self() {
                let _ = s.close_panel(NAME);
            } else {
                saving.show_note("Saved; restart yamato to apply.", false);
            }
        }
        Err(e) => saving.show_note(&e, true),
    });
    panel
}

impl View {
    fn new() -> Self {
        let title = gtk::Label::builder().label("設定 · Settings").xalign(0.0).css_classes(["panel-title"]).build();
        let path = config_path();
        let subtitle = gtk::Label::builder()
            .label(path.to_string_lossy().replace(&*glib::home_dir().to_string_lossy(), "~"))
            .xalign(0.0)
            .css_classes(["dim", "mono"])
            .build();
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        head.append(&title);
        head.append(&subtitle);

        let form = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["set-form"])
            .build();
        // One width for the label column across the sections.
        let names = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let styles = chips_box();
        form.append(&section("型 · STYLE", &[row(&names, "Style", "switches at once", &styles)]));

        let mut inputs = Vec::new();
        for (title, fields) in groups() {
            let mut rows = Vec::new();
            for field in fields {
                let (widget, input) = input(&field);
                rows.push(row(&names, field.label, field.hint, &widget));
                inputs.push((field, input));
            }
            form.append(&section(title, &rows));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(FORM_MAX_HEIGHT)
            .child(&form)
            .build();

        let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["set-note"]).build();
        note.set_visible(false);
        let open = gtk::Button::builder().label("Open config.toml").css_classes(["chip", "set-button"]).build();
        open.connect_clicked(|_| {
            util::spawn_argv(&["xdg-open", &config_path().to_string_lossy()]);
        });
        let save = gtk::Button::builder().label("Save & restart").css_classes(["chip", "set-button", "set-save"]).build();
        let foot = gtk::Box::builder().css_classes(["set-foot"]).halign(gtk::Align::End).build();
        foot.append(&open);
        foot.append(&save);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["set-panel"])
            .build();
        root.append(&head);
        root.append(&scroll);
        root.append(&note);
        root.append(&foot);
        Self { root, styles, inputs, note, save }
    }

    /// Style chips, rebuilt on open: styles come and go on disk.
    fn fill_styles(&self, shell: &Shell) {
        while let Some(child) = self.styles.first_child() {
            self.styles.remove(&child);
        }
        let style = shell.style();
        let current = style.current();
        let mut group: Option<gtk::ToggleButton> = None;
        for name in style.list() {
            let chip = chip(&name);
            chip.set_active(name == current);
            chip.set_group(group.as_ref());
            group.get_or_insert_with(|| chip.clone());
            let s = shell.clone();
            chip.connect_toggled(move |chip| {
                if chip.is_active()
                    && s.style().current() != name
                    && let Err(e) = s.style().apply(&name)
                {
                    log::warn!("settings: style {name}: {e}");
                }
            });
            self.styles.append(&chip);
        }
    }

    /// Fills the form from the file as it is now, not as yamato read it at startup.
    fn load(&self) -> Result<(), String> {
        let table = read_table(&config_path())?;
        for (field, input) in &self.inputs {
            let value = table
                .get(field.section)
                .and_then(|t| t.get(field.key))
                .unwrap_or(&field.default);
            set(input, value);
        }
        Ok(())
    }

    /// Writes the form into config.toml; Ok(false) when nothing changed.
    fn store(&self, path: &Path) -> Result<bool, String> {
        let mut values = Vec::new();
        for (field, input) in &self.inputs {
            values.push((field, get(field.kind, input).map_err(|e| format!("{}: {e}", field.label))?));
        }
        let mut table = read_table(path)?;
        let mut changed = false;
        for (field, value) in values {
            changed |= apply(&mut table, field, value)?;
        }
        if !changed {
            return Ok(false);
        }
        let text = toml::to_string(&table).map_err(|e| e.to_string())?;
        write(path, &text)?;
        Ok(true)
    }

    fn show_note(&self, text: &str, error: bool) {
        self.note.set_label(text);
        if error { self.note.add_css_class("error") } else { self.note.remove_css_class("error") }
        self.note.set_visible(true);
    }
}

fn config_path() -> PathBuf {
    util::config_dir().join("config.toml")
}

/// A missing file is an empty table; one that does not parse is an error, so Save
/// never replaces a file it could not read.
fn read_table(path: &Path) -> Result<toml::Table, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => text.parse().map_err(|e| format!("config.toml does not parse, left alone: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The old file to config.toml.bak, the new one written beside it and renamed in.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    if path.exists() {
        std::fs::copy(path, path.with_extension("toml.bak")).map_err(err)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// Sets one key: written when the file has it or the value differs from the
/// default, so an untouched form adds nothing.
fn apply(table: &mut toml::Table, field: &Field, mut value: Value) -> Result<bool, String> {
    let present = table.get(field.section).and_then(|t| t.get(field.key));
    if field.kind == Kind::Modules
        && let (Some(Value::Array(had)), Value::Array(now)) = (present, &mut value)
    {
        // Names the chips do not offer stay; the order is not a change.
        now.extend(had.iter().filter(|v| !v.as_str().is_some_and(|n| BAR_MODULES.contains(&n))).cloned());
        if had.len() == now.len() && now.iter().all(|v| had.contains(v)) {
            return Ok(false);
        }
    }
    if present == Some(&value) || (present.is_none() && value == field.default) {
        return Ok(false);
    }
    let section = table
        .entry(field.section)
        .or_insert_with(|| Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("config.toml: `{}` is not a table", field.section))?;
    section.insert(field.key.to_owned(), value);
    Ok(true)
}

fn input(field: &Field) -> (gtk::Widget, Input) {
    match field.kind {
        Kind::Bool => {
            let switch = gtk::Switch::builder().halign(gtk::Align::Start).valign(gtk::Align::Center).build();
            (switch.clone().upcast(), Input::Switch(switch))
        }
        Kind::Choice(options) => {
            let flow = chips_box();
            let mut chips = Vec::new();
            for (value, label) in options {
                let chip = chip(label);
                chip.set_group(chips.first().map(|(_, c): &(String, gtk::ToggleButton)| c));
                flow.append(&chip);
                chips.push((value.to_string(), chip));
            }
            (flow.upcast(), Input::Chips(chips))
        }
        Kind::Modules => {
            let flow = chips_box();
            let chips: Vec<_> = BAR_MODULES
                .iter()
                .map(|name| {
                    let chip = chip(name);
                    flow.append(&chip);
                    (name.to_string(), chip)
                })
                .collect();
            (flow.upcast(), Input::Chips(chips))
        }
        _ => {
            let entry = gtk::Entry::builder().hexpand(true).css_classes(["set-entry"]).build();
            // The default shows through an emptied entry.
            let default = format(&field.default);
            if !default.is_empty() {
                entry.set_placeholder_text(Some(&default));
            }
            (entry.clone().upcast(), Input::Entry(entry))
        }
    }
}

fn set(input: &Input, value: &Value) {
    match input {
        Input::Entry(entry) => entry.set_text(&format(value)),
        Input::Switch(switch) => switch.set_active(value.as_bool().unwrap_or(false)),
        Input::Chips(chips) => {
            let on: Vec<&str> = match value {
                Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
                Value::String(s) => vec![s.as_str()],
                _ => Vec::new(),
            };
            for (name, chip) in chips {
                chip.set_active(on.contains(&name.as_str()));
            }
        }
    }
}

fn get(kind: Kind, input: &Input) -> Result<Value, String> {
    match input {
        Input::Entry(entry) => parse(kind, &entry.text()),
        Input::Switch(switch) => Ok(Value::Boolean(switch.is_active())),
        Input::Chips(chips) => {
            let on = chips.iter().filter(|(_, c)| c.is_active()).map(|(name, _)| name.clone());
            Ok(match kind {
                Kind::Modules => Value::Array(on.map(Value::String).collect()),
                // A choice with none on (a file value it does not offer) keeps the first.
                _ => Value::String(on.into_iter().next().unwrap_or_else(|| chips[0].0.clone())),
            })
        }
    }
}

/// An entry's text as the kind's TOML value.
fn parse(kind: Kind, text: &str) -> Result<Value, String> {
    let text = text.trim();
    let items = || text.split(',').map(str::trim).filter(|s| !s.is_empty());
    Ok(match kind {
        Kind::Int => Value::Integer(text.parse().map_err(|_| format!("`{text}` is not a whole number"))?),
        Kind::Float => {
            let n: f64 = text.replace(',', ".").parse().map_err(|_| format!("`{text}` is not a number"))?;
            Value::Float(n)
        }
        Kind::Strings => Value::Array(items().map(|s| Value::String(s.to_owned())).collect()),
        Kind::Ints => Value::Array(
            items()
                .map(|s| s.parse().map(Value::Integer).map_err(|_| format!("`{s}` is not a whole number")))
                .collect::<Result<_, _>>()?,
        ),
        _ => Value::String(text.to_owned()),
    })
}

/// A TOML value as entry text: lists comma-separated.
fn format(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(format).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn section(title: &str, rows: &[gtk::Box]) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section", "set-section"])
        .build();
    section.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["section-title"]).build());
    for row in rows {
        section.append(row);
    }
    section
}

fn row(group: &gtk::SizeGroup, label: &str, hint: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .css_classes(["set-names"])
        .build();
    names.append(&gtk::Label::builder().label(label).xalign(0.0).build());
    if !hint.is_empty() {
        names.append(&gtk::Label::builder().label(hint).xalign(0.0).wrap(true).max_width_chars(22).css_classes(["dim", "set-hint"]).build());
    }
    group.add_widget(&names);
    let row = gtk::Box::builder().css_classes(["set-row"]).build();
    row.append(&names);
    widget.as_ref().set_hexpand(true);
    widget.as_ref().set_valign(gtk::Align::Center);
    row.append(widget);
    row
}

fn chips_box() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(5)
        // A FlowBox takes its gaps from properties, not from CSS border-spacing.
        .row_spacing(6)
        .column_spacing(6)
        .css_classes(["set-chips"])
        .build()
}

fn chip(label: &str) -> gtk::ToggleButton {
    gtk::ToggleButton::builder().label(label).focus_on_click(false).css_classes(["chip", "set-chip"]).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &'static str) -> Field {
        groups().into_iter().flat_map(|(_, f)| f).find(|f| f.key == key).unwrap()
    }

    #[test]
    fn parses_entries() {
        assert_eq!(parse(Kind::Int, " 5 "), Ok(Value::Integer(5)));
        assert!(parse(Kind::Int, "5.5").is_err());
        assert_eq!(parse(Kind::Float, "49,8"), Ok(Value::Float(49.8)));
        assert_eq!(
            parse(Kind::Ints, "1, 2,3,"),
            Ok(Value::Array(vec![Value::Integer(1), Value::Integer(2), Value::Integer(3)]))
        );
        assert_eq!(parse(Kind::Strings, ""), Ok(Value::Array(vec![])));
        assert_eq!(format(&field("rank_thresholds").default), "1, 2, 3, 4, 5, 6, 8");
    }

    #[test]
    fn defaults_are_not_written() {
        let mut table: toml::Table = "[bar]\nlayout = \"ii\"\n".parse().unwrap();
        let step = field("step");
        assert_eq!(apply(&mut table, &step, step.default.clone()), Ok(false));
        assert!(!table.contains_key("audio"));
        assert_eq!(apply(&mut table, &step, Value::Integer(5)), Ok(true));
        assert_eq!(table["audio"]["step"], Value::Integer(5));
        // A key the file has is kept even at the default.
        let layout = field("layout");
        assert_eq!(apply(&mut table, &layout, Value::String("".into())), Ok(true));
        assert_eq!(table["bar"]["layout"], Value::String("".into()));
    }

    #[test]
    fn hidden_modules_order_and_unknown_names() {
        let mut table: toml::Table = "[bar]\nhide = [\"rank\", \"mine\", \"next_up\"]\n".parse().unwrap();
        let hide = field("hide");
        let chips = |names: &[&str]| Value::Array(names.iter().map(|n| Value::String(n.to_string())).collect());
        assert_eq!(apply(&mut table, &hide, chips(&["next_up", "rank"])), Ok(false));
        assert_eq!(apply(&mut table, &hide, chips(&["rank"])), Ok(true));
        assert_eq!(table["bar"]["hide"], chips(&["rank", "mine"]));
    }

    #[test]
    fn not_a_table_is_an_error() {
        let mut table: toml::Table = "audio = 3\n".parse().unwrap();
        assert!(apply(&mut table, &field("step"), Value::Integer(5)).is_err());
    }

    #[test]
    fn store_keeps_unknown_keys_and_backs_up() {
        let dir = std::env::temp_dir().join(format!("yamato-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[bar]\nlayout = \"ii\"\n[mine]\nx = 1\n").unwrap();
        let mut table = read_table(&path).unwrap();
        assert!(apply(&mut table, &field("max_chars"), Value::Integer(60)).unwrap());
        write(&path, &toml::to_string(&table).unwrap()).unwrap();
        let back = read_table(&path).unwrap();
        assert_eq!(back["mine"]["x"], Value::Integer(1));
        assert_eq!(back["media"]["max_chars"], Value::Integer(60));
        assert!(std::fs::read_to_string(dir.join("config.toml.bak")).unwrap().contains("[mine]"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_file_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("yamato-settings-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[bar\n").unwrap();
        assert!(read_table(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
