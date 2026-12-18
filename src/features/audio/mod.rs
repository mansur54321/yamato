//! Sound: the volume bar module, the volume OSD, the `volume`/`mic` commands and the
//! mixer panel (output devices, microphone, per-app streams).

pub mod pulse;
pub(crate) mod slider;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gdk, glib, pango, prelude::*};
use serde::Deserialize;

use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;
use crate::{config, util};
use pulse::{Audio, AudioState, Device, Stream};
use slider::Slider;

/// Glyphs and mute-button tooltips for one kind of level.
struct Look {
    icons: (&'static str, &'static str),
    glyph: &'static str,
    muted: &'static str,
    mute: &'static str,
    unmute: &'static str,
}

const SPEAKER: Look = Look { icons: ("volume_up", "volume_off"), glyph: "音", muted: "静", mute: m!("Mute"), unmute: m!("Unmute") };
const MIC: Look = Look { icons: ("mic", "mic_off"), glyph: "声", muted: "黙", mute: m!("Mute microphone"), unmute: m!("Unmute microphone") };

#[derive(Clone, Copy, Deserialize)]
#[serde(default)]
struct Config {
    /// Percent per scroll notch or arrow key.
    step: i32,
    /// Upper limit in percent for scrolling, sliders and the commands.
    max_volume: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self { step: 2, max_volume: 150 }
    }
}

impl Config {
    fn load() -> Self {
        let cfg: Config = config::section("audio");
        Self { step: cfg.step.max(1), max_volume: cfg.max_volume.max(1) }
    }
}

pub(super) fn output_slider() -> Slider {
    let cfg = Config::load();
    let slider = Slider::new(f64::from(cfg.max_volume) / 100., f64::from(cfg.step) / 100.);
    slider.connect_map(|s| {
        let cfg = Config::load();
        s.set_range(f64::from(cfg.max_volume) / 100., f64::from(cfg.step) / 100.);
    });
    slider
}

pub fn init(shell: &Shell) {
    let Some(audio) = Audio::new() else { return };
    shell.provide(audio.clone());
    watch_osd(shell.clone(), &audio);
    register_commands(shell);
    shell.register_panel("audio", move |shell| build_panel(shell, &audio, Config::load()));
}

fn percent(volume: f64) -> i32 {
    (volume * 100.0).round() as i32
}

/// `current` moved by `delta` percent within 0..=max; a level already above the
/// maximum (set elsewhere) can still be stepped down.
fn step_percent(current: f64, delta: i32, max_pct: i32) -> f64 {
    let pct = percent(current);
    (pct + delta).clamp(0, max_pct.max(pct)) as f64 / 100.0
}

// ---- OSD --------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Level {
    sink: String,
    percent: i32,
    mute: bool,
}

impl Level {
    fn of(sink: &Device) -> Self {
        Self { sink: sink.name.clone(), percent: percent(sink.volume), mute: sink.mute }
    }
}

/// Whether the OSD should show: only when the same device changes level, not for the
/// first reading, a reconnect or a switch to another device. Updates the baseline.
fn osd_change(last: &mut Option<Level>, next: Option<Level>) -> bool {
    let show = matches!((&*last, &next), (Some(a), Some(b)) if a.sink == b.sink && a != b);
    *last = next;
    show
}

fn watch_osd(shell: Shell, audio: &Audio) {
    let last = RefCell::new(None);
    audio.connect_changed(move |state| {
        let sink = state.sink();
        if osd_change(&mut last.borrow_mut(), sink.map(Level::of))
            && !shell.is_panel_open("audio")
            && !shell.is_panel_open("instruments") && !shell.is_panel_open("quick")
            && let Some(sink) = sink
        {
            if sink.mute {
                shell.osd().show(SPEAKER.muted, t!("Muted"), Some(0.0));
            } else {
                let text = t!("Volume  {}%", percent(sink.volume));
                shell.osd().show(SPEAKER.glyph, &text, Some(sink.volume.min(1.0)));
            }
        }
        glib::ControlFlow::Continue
    });
}

// ---- commands ---------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Change {
    Volume(f64),
    Mute(bool),
}

fn parse_change(arg: &str, volume: f64, mute: bool, max_pct: i32) -> Result<Change, String> {
    match arg {
        "mute" => return Ok(Change::Mute(true)),
        "unmute" => return Ok(Change::Mute(false)),
        "toggle" => return Ok(Change::Mute(!mute)),
        _ => {}
    }
    let number = arg.strip_suffix('%').unwrap_or(arg);
    let parse = |digits: &str| {
        digits
            .parse::<u32>()
            .map(|n| n.min(10_000) as i32)
            .map_err(|_| format!("expected +N, -N, N, mute, unmute or toggle, got `{arg}`"))
    };
    if let Some(digits) = number.strip_prefix('+') {
        return Ok(Change::Volume(step_percent(volume, parse(digits)?, max_pct)));
    }
    if let Some(digits) = number.strip_prefix('-') {
        return Ok(Change::Volume(step_percent(volume, -parse(digits)?, max_pct)));
    }
    Ok(Change::Volume(parse(number)?.min(max_pct) as f64 / 100.0))
}

fn describe(device: &Device) -> String {
    format!("{}%{}", percent(device.volume), if device.mute { " muted" } else { "" })
}

fn register_commands(shell: &Shell) {
    shell.register_command("volume", "[+N|-N|N|mute|unmute|toggle]  output volume", move |shell, args| {
        let cfg = Config::load();
        let audio = shell.get::<Audio>().ok_or("no audio service")?;
        let state = audio.state();
        let sink = state.sink().ok_or("no output device")?;
        let Some(arg) = args.first() else {
            return Ok(describe(sink));
        };
        match parse_change(arg, sink.volume, sink.mute, cfg.max_volume)? {
            Change::Volume(volume) => audio.set_sink_volume(&sink.name, volume),
            Change::Mute(mute) => audio.set_sink_mute(&sink.name, mute),
        }
        audio.state().sink().map(describe).ok_or_else(|| "no output device".to_owned())
    });
    shell.register_command("mic", "[+N|-N|N|mute|unmute|toggle]  microphone volume", move |shell, args| {
        let cfg = Config::load();
        let audio = shell.get::<Audio>().ok_or("no audio service")?;
        let state = audio.state();
        let source = state.source.as_ref().ok_or("no input device")?;
        let Some(arg) = args.first() else {
            return Ok(describe(source));
        };
        match parse_change(arg, source.volume, source.mute, cfg.max_volume)? {
            Change::Volume(volume) => audio.set_source_volume(volume),
            Change::Mute(mute) => audio.set_source_mute(mute),
        }
        audio.state().source.as_ref().map(describe).ok_or_else(|| "no input device".to_owned())
    });
}

// ---- bar module -------------------------------------------------------------------

/// `notches` wheel steps on the output volume (up is positive), as over the module.
pub(super) fn wheel(shell: &Shell, notches: i32) {
    let Some(audio) = shell.get::<Audio>() else { return };
    let cfg = Config::load();
    let state = audio.state();
    if let Some(sink) = state.sink() {
        audio.set_sink_volume(&sink.name, step_percent(sink.volume, notches * cfg.step, cfg.max_volume));
    }
}

pub fn volume(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(audio) = shell.get::<Audio>() else {
        return util::placeholder("volume");
    };
    let glyph = gtk::Label::builder().css_classes(["audio-glyph", "display"]).build();
    let level = gtk::Label::builder().css_classes(["audio-percent", "pixel"]).build();
    let root = gtk::Box::builder().css_classes(["module", "volume"]).visible(false).build();
    root.append(&glyph);
    root.append(&level);
    shell.anchor_panel("audio", &root);
    util::set_pointer(&root);

    let s = shell.clone();
    super::workspaces::on_scroll_steps(&root, move |step| wheel(&s, -step));

    // On press, like the media module: a release comes after the focus loss closed the panel.
    // Right click cycles output devices (speakers <-> headphones).
    let click = gtk::GestureClick::builder().button(0).build();
    let (shell, target) = (shell.clone(), audio.clone());
    click.connect_pressed(move |gesture, _, _, _| match gesture.current_button() {
        1 => {
            if let Err(e) = shell.toggle_panel("audio") {
                log::warn!("audio: {e}");
            }
        }
        2 => {
            if let Some(sink) = target.state().sink() {
                target.set_sink_mute(&sink.name, !sink.mute);
            }
        }
        3 => {
            let state = target.state();
            if state.sinks.len() >= 2 {
                let cur = state.sinks.iter().position(|d| Some(&d.name) == state.default_sink.as_ref()).unwrap_or(0);
                let next = &state.sinks[(cur + 1) % state.sinks.len()];
                target.set_default_sink(&next.name);
                shell.osd().show(SPEAKER.glyph, &next.description, Some(next.volume.min(1.0)));
            }
        }
        _ => {}
    });
    root.add_controller(click);

    update_bar(&root, &glyph, &level, &audio.state());
    audio.connect_changed(glib::clone!(
        #[weak]
        root,
        #[weak]
        glyph,
        #[weak]
        level,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |state: &AudioState| {
            update_bar(&root, &glyph, &level, state);
            glib::ControlFlow::Continue
        }
    ));
    root.upcast()
}

fn update_bar(root: &gtk::Box, glyph: &gtk::Label, level: &gtk::Label, state: &AudioState) {
    let Some(sink) = state.sink() else {
        if root.is_visible() {
            root.set_visible(false);
        }
        return;
    };
    let g = if sink.mute { SPEAKER.muted } else { SPEAKER.glyph };
    if glyph.label() != g {
        glyph.set_label(g);
    }
    let pct = format!("{}%", percent(sink.volume));
    if level.label() != pct {
        level.set_label(&pct);
    }
    if root.tooltip_text().as_deref() != Some(sink.description.as_str()) {
        root.set_tooltip_text(Some(&sink.description));
    }
    set_class(root, "muted", sink.mute);
    if !root.is_visible() {
        root.set_visible(true);
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

// ---- panel ------------------------------------------------------------------------

/// Mute button, slider and percentage for one sink, source or stream.
struct LevelRow {
    root: gtk::Box,
    mute: gtk::Button,
    slider: Slider,
    look: &'static Look,
}

impl LevelRow {
    fn new(look: &'static Look, cfg: Config, label: &str, on_volume: impl Fn(f64) + 'static, on_mute: impl Fn() + 'static) -> Self {
        let mute = gtk::Button::builder()
            .child(&util::icon(look.icons.0))
            .tooltip_text(crate::i18n::tr(look.mute))
            .css_classes(["icon-button", "audio-mute"])
            .build();
        mute.connect_clicked(move |_| on_mute());
        let slider = Slider::new(cfg.max_volume as f64 / 100.0, cfg.step as f64 / 100.0);
        // `[audio]` changed: the limit and the step follow without a restart.
        let weak = slider.downgrade();
        config::connect_changed(move || match weak.upgrade() {
            Some(slider) => {
                let cfg = Config::load();
                slider.set_range(cfg.max_volume as f64 / 100.0, cfg.step as f64 / 100.0);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        slider.set_hexpand(true);
        slider.add_css_class("control-scale");
        slider.set_valign(gtk::Align::Center);
        slider.update_property(&[gtk::accessible::Property::Label(label)]);
        let level = gtk::Label::builder()
            .label("0%")
            .xalign(1.0)
            .css_classes(["audio-level-percent", "pixel"])
            .build();
        slider.connect_value(glib::clone!(
            #[weak]
            level,
            move |volume, user| {
                let pct = format!("{}%", percent(volume));
                if level.label() != pct {
                    level.set_label(&pct);
                }
                if user {
                    on_volume(volume);
                }
            }
        ));
        let root = gtk::Box::builder().css_classes(["audio-level"]).build();
        root.append(&mute);
        root.append(&slider);
        root.append(&level);
        Self { root, mute, slider, look }
    }

    fn show(&self, volume: f64, mute: bool) {
        self.slider.set_value(volume);
        let icon_name = if mute { self.look.icons.1 } else { self.look.icons.0 };
        if let Some(icon) = self.mute.child().and_downcast::<gtk::Label>()
            && icon.label() != icon_name
        {
            icon.set_label(icon_name);
        }
        let tip = crate::i18n::tr(if mute { self.look.unmute } else { self.look.mute });
        if self.mute.tooltip_text().as_deref() != Some(tip) {
            self.mute.set_tooltip_text(Some(tip));
        }
        set_class(&self.root, "muted", mute);
    }
}

struct SinkRow {
    name: String,
    description: String,
    button: gtk::Button,
}

struct AppRow {
    index: u32,
    root: gtk::Box,
    name: gtk::Label,
    route: Option<gtk::Button>,
    level: LevelRow,
}

impl AppRow {
    /// `record`: a recording stream (source output) rather than a playback one.
    fn new(audio: &Rc<Audio>, cfg: Config, stream: &Stream, record: bool) -> Self {
        let head = gtk::Box::builder().css_classes(["audio-app-head"]).build();
        if let Some(icon) = stream.icon.as_deref()
            && gtk::IconTheme::for_display(&head.display()).has_icon(icon)
        {
            head.append(&gtk::Image::builder().icon_name(icon).pixel_size(16).build());
        }
        let name = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(24)
            .css_classes(["audio-app-name"])
            .build();
        head.append(&name);
        let index = stream.index;
        let route = if !record {
            let btn = gtk::Button::builder()
                .css_classes(["chip", "audio-route"])
                .tooltip_text(t!("Move the application's sound to the next device"))
                .focus_on_click(false)
                .visible(false)
                .build();
            util::set_pointer(&btn);
            let a = audio.clone();
            btn.connect_clicked(move |_| {
                let state = a.state();
                if state.sinks.len() < 2 {
                    return;
                }
                let cur_sink = state.streams.iter().find(|s| s.index == index).map(|s| s.device_index);
                let pos = cur_sink
                    .and_then(|idx| state.sinks.iter().position(|d| d.index == idx))
                    .unwrap_or(0);
                let next = &state.sinks[(pos + 1) % state.sinks.len()];
                a.move_sink_input(index, &next.name);
            });
            head.append(&btn);
            Some(btn)
        } else {
            None
        };
        let (writer, muter) = (audio.clone(), audio.clone());
        let level = LevelRow::new(
            if record { &MIC } else { &SPEAKER },
            cfg,
            &t!("Volume · {}", stream.app),
            move |volume| {
                if record {
                    writer.set_record_volume(index, volume)
                } else {
                    writer.set_stream_volume(index, volume)
                }
            },
            move || {
                let state = muter.state();
                let list = if record { &state.records } else { &state.streams };
                let Some(mute) = list.iter().find(|s| s.index == index).map(|s| s.mute) else { return };
                if record {
                    muter.set_record_mute(index, !mute);
                } else {
                    muter.set_stream_mute(index, !mute);
                }
            },
        );
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["audio-app"])
            .build();
        root.append(&head);
        root.append(&level.root);
        Self { index, root, name, route, level }
    }

    fn update(&self, stream: &Stream, sinks: &[Device]) {
        self.name.set_label(&stream.app);
        self.root.set_tooltip_text(Some(&stream.title).filter(|t| !t.is_empty()).map(String::as_str));
        if let Some(btn) = &self.route {
            let show = sinks.len() >= 2;
            btn.set_visible(show);
            if show {
                let label = sinks
                    .iter()
                    .find(|d| d.index == stream.device_index)
                    .map(|d| short_device(&d.description))
                    .unwrap_or_else(|| t!("Output").into());
                if btn.label().as_deref() != Some(label.as_str()) {
                    btn.set_label(&label);
                }
            }
        }
        self.level.slider.set_sensitive(stream.writable);
        self.level.show(stream.volume, stream.mute);
    }
}

fn short_device(desc: &str) -> String {
    let mut s: String = desc.chars().take(16).collect();
    if desc.chars().count() > 16 {
        s.push('…');
    }
    s
}

struct Mixer {
    audio: Rc<Audio>,
    root: gtk::Box,
    open: Cell<bool>,
    output: LevelRow,
    output_empty: gtk::Label,
    sinks: gtk::Box,
    sink_rows: RefCell<Vec<SinkRow>>,
    input_section: gtk::Box,
    input: LevelRow,
    sources: gtk::Box,
    source_rows: RefCell<Vec<SinkRow>>,
    apps_scroll: gtk::ScrolledWindow,
    apps: gtk::Box,
    app_rows: RefCell<Vec<AppRow>>,
    apps_empty: gtk::Label,
}

fn section(class: &str, title: &str) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section", class])
        .build();
    section.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["section-title"]).build());
    section
}

fn empty_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(["audio-empty", "dim"])
        .build()
}

impl Mixer {
    fn new(audio: Rc<Audio>, cfg: Config) -> Rc<Self> {
        let (writer, muter) = (audio.clone(), audio.clone());
        let output = LevelRow::new(
            &SPEAKER,
            cfg,
            t!("Volume"),
            move |volume| {
                if let Some(sink) = writer.state().sink() {
                    writer.set_sink_volume(&sink.name, volume);
                }
            },
            move || {
                if let Some(sink) = muter.state().sink() {
                    muter.set_sink_mute(&sink.name, !sink.mute);
                }
            },
        );
        let output_empty = empty_label(t!("No output devices"));
        let sinks = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["audio-sinks"])
            .build();
        let out = section("audio-output", t!("Output"));
        out.append(&output.root);
        out.append(&output_empty);
        out.append(&sinks);

        let (writer, muter) = (audio.clone(), audio.clone());
        let input = LevelRow::new(
            &MIC,
            cfg,
            t!("Microphone"),
            move |volume| writer.set_source_volume(volume),
            move || {
                if let Some(source) = muter.state().source {
                    muter.set_source_mute(!source.mute);
                }
            },
        );
        let sources = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["audio-sinks"])
            .build();
        let input_section = section("audio-input", t!("Microphone"));
        input_section.append(&input.root);
        input_section.append(&sources);

        let apps = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["audio-apps"])
            .build();
        let apps_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(240)
            .child(&apps)
            .build();
        let apps_empty = empty_label(t!("No application is playing sound yet"));
        let streams = section("audio-streams", t!("Applications"));
        streams.append(&apps_scroll);
        streams.append(&apps_empty);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["audio-panel"])
            .build();
        root.append(&out);
        root.append(&input_section);
        root.append(&streams);

        Rc::new(Mixer {
            audio,
            root,
            open: Cell::new(false),
            output,
            output_empty,
            sinks,
            sink_rows: RefCell::new(Vec::new()),
            input_section,
            input,
            sources,
            source_rows: RefCell::new(Vec::new()),
            apps_scroll,
            apps,
            app_rows: RefCell::new(Vec::new()),
            apps_empty,
        })
    }

    fn refresh(&self, state: &AudioState) {
        let sink = state.sink();
        self.output.root.set_visible(sink.is_some());
        if let Some(sink) = sink {
            self.output.show(sink.volume, sink.mute);
        }
        self.output_empty.set_visible(sink.is_none());
        self.output_empty.set_label(if state.connected { t!("No output devices") } else { t!("No connection to the audio server") });
        self.update_sinks(state);

        self.input_section.set_visible(state.source.is_some() || !state.sources.is_empty());
        if let Some(source) = &state.source {
            self.input.show(source.volume, source.mute);
        }
        self.update_sources(state);

        self.update_apps(&state.streams, &state.sinks);
        self.apps_scroll.set_visible(!state.streams.is_empty());
        self.apps_empty.set_visible(state.streams.is_empty());
    }

    fn update_sources(&self, state: &AudioState) {
        let show_list = state.sources.len() >= 2;
        self.sources.set_visible(show_list);
        if !show_list {
            return;
        }
        let same = {
            let rows = self.source_rows.borrow();
            rows.len() == state.sources.len()
                && rows.iter().zip(&state.sources).all(|(r, s)| r.name == s.name && r.description == s.description)
        };
        if !same {
            for row in self.source_rows.take() {
                self.sources.remove(&row.button);
            }
            let rows = state
                .sources
                .iter()
                .map(|src| {
                    let label = gtk::Label::builder()
                        .label(&src.description)
                        .xalign(0.0)
                        .ellipsize(pango::EllipsizeMode::End)
                        .max_width_chars(36)
                        .build();
                    let button = gtk::Button::builder()
                        .child(&label)
                        .tooltip_text(t!("Use for recording"))
                        .css_classes(["row", "audio-sink"])
                        .build();
                    util::set_pointer(&button);
                    let (audio, name) = (self.audio.clone(), src.name.clone());
                    button.connect_clicked(move |_| audio.set_default_source(&name));
                    self.sources.append(&button);
                    SinkRow { name: src.name.clone(), description: src.description.clone(), button }
                })
                .collect();
            *self.source_rows.borrow_mut() = rows;
        }
        for row in self.source_rows.borrow().iter() {
            let current = state.default_source.as_deref() == Some(row.name.as_str());
            set_class(&row.button, "selected", current);
        }
    }

    fn update_sinks(&self, state: &AudioState) {
        let same = {
            let rows = self.sink_rows.borrow();
            rows.len() == state.sinks.len()
                && rows.iter().zip(&state.sinks).all(|(r, s)| r.name == s.name && r.description == s.description)
        };
        if !same {
            for row in self.sink_rows.take() {
                self.sinks.remove(&row.button);
            }
            let rows = state.sinks.iter().map(|sink| self.sink_row(sink)).collect();
            *self.sink_rows.borrow_mut() = rows;
        }
        let sink = state.sink();
        for row in self.sink_rows.borrow().iter() {
            let current = sink.is_some_and(|d| d.name == row.name);
            set_class(&row.button, "selected", current);
        }
    }

    fn sink_row(&self, sink: &Device) -> SinkRow {
        let label = gtk::Label::builder()
            .label(&sink.description)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(36)
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .tooltip_text(t!("Use for output"))
            .css_classes(["row", "audio-sink"])
            .build();
        util::set_pointer(&button);
        let (audio, name) = (self.audio.clone(), sink.name.clone());
        button.connect_clicked(move |_| audio.set_default_sink(&name));
        self.sinks.append(&button);
        SinkRow { name: sink.name.clone(), description: sink.description.clone(), button }
    }

    fn update_apps(&self, streams: &[Stream], sinks: &[Device]) {
        sync_app_rows(&self.audio, Config::load(), &self.apps, &mut self.app_rows.borrow_mut(), streams, sinks, false);
    }
}

/// Updates rows in place so a slider being dragged is never rebuilt.
fn sync_app_rows(
    audio: &Rc<Audio>,
    cfg: Config,
    list: &gtk::Box,
    rows: &mut Vec<AppRow>,
    streams: &[Stream],
    sinks: &[Device],
    record: bool,
) {
    rows.retain(|row| {
        let keep = streams.iter().any(|s| s.index == row.index);
        if !keep {
            list.remove(&row.root);
        }
        keep
    });
    for stream in streams {
        if let Some(row) = rows.iter().find(|r| r.index == stream.index) {
            row.update(stream, sinks);
            continue;
        }
        let row = AppRow::new(audio, cfg, stream, record);
        list.append(&row.root);
        row.update(stream, sinks);
        rows.push(row);
    }
}

// ---- Win+G overlay ------------------------------------------------------------------

/// One tab of the overlay's volume mixer: the apps playing (or, with `record`,
/// recording) and the choice of the default output (input) below them.
struct OverlayPage {
    audio: Rc<Audio>,
    record: bool,
    apps: gtk::Box,
    app_rows: RefCell<Vec<AppRow>>,
    empty: gtk::Label,
    devices: gtk::Box,
    device_rows: RefCell<Vec<SinkRow>>,
}

pub fn overlay_page(audio: &Rc<Audio>, record: bool) -> gtk::Widget {
    let apps = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["audio-apps"])
        .build();
    let empty = gtk::Label::builder()
        .label(t!("No active applications"))
        .vexpand(true)
        .css_classes(["audio-empty", "dim"])
        .build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    body.append(&apps);
    body.append(&empty);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&body)
        .build();
    let devices = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["audio-sinks", "overlay-devices"])
        .build();
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["audio-panel", "overlay-mixer-page"])
        .build();
    root.append(&scroll);
    root.append(&gtk::Box::builder().css_classes(["separator"]).build());
    root.append(&devices);

    let page = Rc::new(OverlayPage {
        audio: audio.clone(),
        record,
        apps,
        app_rows: RefCell::default(),
        empty,
        devices,
        device_rows: RefCell::default(),
    });
    page.refresh(&audio.state());
    let weak = Rc::downgrade(&page);
    let r = root.downgrade();
    audio.connect_changed(move |state| {
        let (Some(page), Some(root)) = (weak.upgrade(), r.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if root.is_mapped() {
            page.refresh(state);
        }
        glib::ControlFlow::Continue
    });
    // The root keeps the page alive through this handler.
    root.connect_map(move |_| page.refresh(&page.audio.state()));
    root.upcast()
}

impl OverlayPage {
    fn refresh(&self, state: &AudioState) {
        let streams = if self.record { &state.records } else { &state.streams };
        sync_app_rows(&self.audio, Config::load(), &self.apps, &mut self.app_rows.borrow_mut(), streams, &state.sinks, self.record);
        self.empty.set_visible(streams.is_empty());
        self.empty.set_label(if state.connected { t!("No active applications") } else { t!("No connection to the audio server") });

        let (devices, current) = if self.record {
            (&state.sources, state.default_source.as_deref())
        } else {
            (&state.sinks, state.sink().map(|d| d.name.as_str()))
        };
        let same = {
            let rows = self.device_rows.borrow();
            rows.len() == devices.len()
                && rows.iter().zip(devices).all(|(r, d)| r.name == d.name && r.description == d.description)
        };
        if !same {
            for row in self.device_rows.take() {
                self.devices.remove(&row.button);
            }
            let rows = devices.iter().map(|d| self.device_row(d)).collect();
            *self.device_rows.borrow_mut() = rows;
        }
        for row in self.device_rows.borrow().iter() {
            set_class(&row.button, "selected", current == Some(row.name.as_str()));
        }
    }

    fn device_row(&self, device: &Device) -> SinkRow {
        let row = gtk::Box::builder().css_classes(["overlay-device"]).build();
        row.append(&util::icon(if self.record { "mic" } else { "media_output" }));
        row.append(
            &gtk::Label::builder()
                .label(&device.description)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .max_width_chars(30)
                .build(),
        );
        let button = gtk::Button::builder()
            .child(&row)
            .tooltip_text(if self.record { t!("Use for recording") } else { t!("Use for output") })
            .css_classes(["row", "audio-sink"])
            .build();
        let (audio, name, record) = (self.audio.clone(), device.name.clone(), self.record);
        button.connect_clicked(move |_| {
            if record {
                audio.set_default_source(&name)
            } else {
                audio.set_default_sink(&name)
            }
        });
        self.devices.append(&button);
        SinkRow { name: device.name.clone(), description: device.description.clone(), button }
    }
}

fn build_panel(shell: &Shell, audio: &Rc<Audio>, cfg: Config) -> Panel {
    let mixer = Mixer::new(audio.clone(), cfg);
    let heading = gtk::Box::builder().css_classes(["mixer-header"]).build();
    let title = gtk::Label::builder().label(t!("Mixer")).css_classes(["panel-title"]).xalign(0.).hexpand(true).build();
    heading.append(&title);
    heading.append(&crate::features::media::output_meter(shell));
    mixer.root.prepend(&heading);
    let panel = Panel::new(shell, "audio", Placement::TopRight, Reveal::Down, &mixer.root);
    let weak = Rc::downgrade(&mixer);
    audio.connect_changed(move |state| {
        let Some(mixer) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if mixer.open.get() {
            mixer.refresh(state);
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&mixer);
    panel.connect_closed(move || {
        if let Some(mixer) = weak.upgrade() {
            mixer.open.set(false);
        }
    });
    let weak = Rc::downgrade(&mixer);
    panel.connect_hidden(move || {
        if let Some(mixer) = weak.upgrade() {
            for row in mixer.app_rows.take() {
                mixer.apps.remove(&row.root);
            }
            for row in mixer.sink_rows.take() {
                mixer.sinks.remove(&row.button);
            }
            for row in mixer.source_rows.take() {
                mixer.sources.remove(&row.button);
            }
            util::trim_heap();
        }
    });
    // The panel keeps the mixer alive through this handler.
    panel.connect_opened(move || {
        mixer.open.set(true);
        mixer.refresh(&mixer.audio.state());
        if mixer.output.root.is_visible() {
            mixer.output.slider.grab_focus();
        }
    });
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(sink: &str, percent: i32, mute: bool) -> Option<Level> {
        Some(Level { sink: sink.into(), percent, mute })
    }

    #[test]
    fn osd_only_for_changes_on_the_same_device() {
        let mut last = None;
        assert!(!osd_change(&mut last, level("a", 40, false)), "first reading");
        assert!(!osd_change(&mut last, level("a", 40, false)), "no change");
        assert!(osd_change(&mut last, level("a", 42, false)));
        assert!(osd_change(&mut last, level("a", 42, true)));
        assert!(!osd_change(&mut last, level("b", 70, false)), "device switch");
        assert!(!osd_change(&mut last, None), "disconnect");
        assert!(!osd_change(&mut last, level("b", 10, false)), "reconnect");
    }

    #[test]
    fn steps_stay_in_range() {
        assert_eq!(step_percent(0.80, 2, 150), 0.82);
        assert_eq!(step_percent(0.01, -2, 150), 0.0);
        assert_eq!(step_percent(1.49, 2, 150), 1.5);
        // Above the limit (set elsewhere): can go down, not further up.
        assert_eq!(step_percent(1.8, 2, 150), 1.8);
        assert_eq!(step_percent(1.8, -2, 150), 1.78);
    }

    #[test]
    fn command_arguments() {
        assert_eq!(parse_change("+5", 0.5, false, 150), Ok(Change::Volume(0.55)));
        assert_eq!(parse_change("-5%", 0.5, false, 150), Ok(Change::Volume(0.45)));
        assert_eq!(parse_change("70", 0.5, false, 150), Ok(Change::Volume(0.7)));
        assert_eq!(parse_change("400", 0.5, false, 150), Ok(Change::Volume(1.5)));
        assert_eq!(parse_change("toggle", 0.5, true, 150), Ok(Change::Mute(false)));
        assert_eq!(parse_change("mute", 0.5, false, 150), Ok(Change::Mute(true)));
        assert!(parse_change("loud", 0.5, false, 150).is_err());
        assert!(parse_change("+", 0.5, false, 150).is_err());
    }
}
