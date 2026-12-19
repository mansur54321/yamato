//! Settings with per-topic pages and previews from the active album. Save
//! backs up the file, keeps unknown keys and applies the changes live.

mod previews;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};
use toml::Value;

use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

const NAME: &str = "settings";
/// Bar modules `[bar] hide` can leave out, in populate_bar's order (features/mod.rs).
const BAR_MODULES: [&str; 20] = [
    "day",
    "style_badge",
    "workspaces",
    "title",
    "clock",
    "recording",
    "updates",
    "next_up",
    "media",
    "weather",
    "tray",
    "resources",
    "keyboard",
    "vpn",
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
    /// Comma-separated strings.
    Strings,
    /// Comma-separated whole numbers.
    Ints,
    /// Positive switches mapped to the hidden module list.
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

/// Keep the persisted keys stable. The UI works in user-facing units and
/// offers positive visibility switches instead of a list of hidden names.
fn groups() -> Vec<(&'static str, Vec<Field>)> {
    use Kind::*;
    let f = |section, key, label, hint, kind, default: Value| Field { section, key, label, hint, kind, default };
    let text = |s: &str| Value::String(s.into());
    vec![
        (
            t!("Bar"),
            vec![
                f(
                    "general",
                    "language",
                    t!("Language"),
                    t!("auto, en or ru. Applies after a restart"),
                    Text,
                    text("auto"),
                ),
                f(
                    "search",
                    "currency",
                    t!("Home currency"),
                    t!("For $100 in the search: auto, or a code such as USD or EUR"),
                    Text,
                    text("auto"),
                ),
                f(
                    "bar",
                    "desktop",
                    t!("Clock and player"),
                    t!("On the desktop in the Yamato, Miku and Akane styles"),
                    Bool,
                    Value::Boolean(true),
                ),
                f("bar", "hide", t!("Bar items"), "", Modules, Value::Array(vec![])),
            ],
        ),
        (
            t!("Sound and music"),
            vec![
                f("audio", "step", t!("Volume step"), t!("One wheel notch or key press"), Int, Value::Integer(2)),
                f("audio", "max_volume", t!("Volume limit"), t!("Maximum amplification"), Int, Value::Integer(150)),
                f(
                    "media",
                    "max_chars",
                    t!("Track title length"),
                    t!("How many characters fit in the bar"),
                    Int,
                    Value::Integer(40),
                ),
                f(
                    "media",
                    "desktop_spectrum",
                    t!("Spectrum under the cover"),
                    t!("In the player and the music icon. Wallpapers work separately"),
                    Bool,
                    Value::Boolean(true),
                ),
            ],
        ),
        (
            t!("Weather"),
            vec![
                f("weather", "name", t!("City"), t!("Name shown in the forecast"), Text, text("Tokyo")),
                f("weather", "lat", t!("Latitude"), t!("From −90 to 90°"), Float, Value::Float(35.6895)),
                f("weather", "lon", t!("Longitude"), t!("From −180 to 180°"), Float, Value::Float(139.6917)),
            ],
        ),
        (
            t!("Light and focus"),
            vec![
                f(
                    "night",
                    "temperature",
                    t!("Color temperature"),
                    t!("The lower the value, the warmer the screen"),
                    Int,
                    Value::Integer(5023),
                ),
                f("night", "from", t!("Night mode from"), t!("Hours and minutes"), Text, text("19:00")),
                f("night", "to", t!("Turn off at"), t!("Hours and minutes"), Text, text("06:30")),
                f("pomodoro", "focus_min", t!("Work time"), "", Int, Value::Integer(25)),
                f("pomodoro", "break_min", t!("Break"), "", Int, Value::Integer(5)),
                f("pomodoro", "long_break_min", t!("Long break"), "", Int, Value::Integer(15)),
            ],
        ),
        (
            t!("Calendar"),
            vec![
                f(
                    "agenda",
                    "google_calendars",
                    t!("Google calendars"),
                    t!("For the service account, comma-separated"),
                    Strings,
                    Value::Array(vec![]),
                ),
                f(
                    "agenda",
                    "rank_thresholds",
                    t!("Activity levels"),
                    t!("Seven thresholds of completed tasks from D to SSS, in ascending order"),
                    Ints,
                    Value::Array([1, 2, 3, 4, 5, 6, 8].map(Value::Integer).to_vec()),
                ),
            ],
        ),
        (
            t!("Widgets"),
            vec![
                f("overlay", "floating_image", t!("Floating image"), t!("File path or link"), Text, text("")),
                f(
                    "overlay",
                    "clickthrough_opacity",
                    t!("Opacity"),
                    t!("For pinned widgets"),
                    Float,
                    Value::Float(0.8),
                ),
                f(
                    "overlay",
                    "darken_screen",
                    t!("Dim the desktop"),
                    t!("When widgets open"),
                    Bool,
                    Value::Boolean(true),
                ),
                f(
                    "crosshair",
                    "code",
                    t!("Game crosshair"),
                    t!("Code from Valorant"),
                    Text,
                    text("0;P;d;1;0l;10;0o;2;1b;0"),
                ),
            ],
        ),
    ]
}

enum Input {
    Entry(gtk::Entry),
    Grades([gtk::Entry; 7]),
    Switch(gtk::Switch),
    Range(gtk::Scale),
    Modules(Vec<(&'static str, gtk::Switch)>),
}

struct View {
    root: gtk::Box,
    scroll: gtk::ScrolledWindow,
    appearance: gtk::Box,
    pages: Vec<gtk::ToggleButton>,
    inputs: Vec<(Field, Input)>,
    note: gtk::Label,
    save: gtk::Button,
    restart: gtk::Button,
}

pub fn init(shell: &Shell) {
    shell.register_panel(NAME, build);
}

pub(super) fn topic(shell: &Shell, group: &str) {
    if shell.open_panel(NAME).is_ok()
        && let Some(view) = shell.get::<View>()
        && let Some(i) = groups().iter().position(|(title, _)| *title == group || *title == crate::i18n::tr(group))
        && let Some(tab) = view.pages.get(i + 1)
    {
        tab.set_active(true);
        tab.grab_focus();
    }
}

fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new(shell));
    shell.provide(view.clone());
    let panel = Panel::new(shell, NAME, Placement::Center, Reveal::Fade, &view.root);
    let (opened, s) = (view.clone(), shell.clone());
    panel.connect_opened(move || {
        let geo = s.focused_monitor().map(|m| m.geometry());
        let (w, h) = geo.map_or((1920, 1080), |r| (r.width(), r.height()));
        super::power::set_class(&opened.root, "compact", w < 960 || h < 710);
        opened.root.set_size_request((w - 86).clamp(610, 932), (h - 120).clamp(385, 612));
        opened.note.set_visible(false);
        opened.pages[0].set_active(true);
        opened.scroll.vadjustment().set_value(0.);
        opened.gallery(&s);
        opened.update_modules(&s);
        if let Err(e) = opened.load() {
            opened.show_note(&e, true);
        }
        opened.save.set_sensitive(false);
        opened.pages[0].grab_focus();
    });

    let do_save = {
        let (saving, s) = (view.clone(), shell.clone());
        Rc::new(move || match saving.store(&config_path()) {
            Ok((changed, rebuild)) => {
                if changed {
                    crate::config::reload();
                    if rebuild {
                        s.rebuild_bars();
                    }
                }
                saving.save.set_sensitive(false);
                saving.show_note(if changed { t!("Settings saved") } else { t!("No changes") }, false);
            }
            Err(e) => saving.show_note(&e, true),
        })
    };
    let on_save = do_save.clone();
    view.save.connect_clicked(move |_| on_save());
    let (restarting, s) = (view.clone(), shell.clone());
    view.restart.connect_clicked(move |_| {
        if util::is_test() {
            restarting.show_note(t!("Restart is disabled in a test session"), false);
        } else if util::restart_self() {
            let _ = s.close_panel(NAME);
        } else {
            restarting.show_note(t!("Could not restart Yamato"), true);
        }
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let v = view.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        use gtk::gdk::Key;
        let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
        if ctrl && matches!(key, Key::s | Key::S | Key::Cyrillic_yeru | Key::Cyrillic_YERU) {
            if v.save.is_sensitive() {
                do_save();
            }
        } else if (ctrl && matches!(key, Key::Tab | Key::ISO_Left_Tab))
            || (v.pages.iter().any(|b| b.is_focus()) && matches!(key, Key::Up | Key::Down))
        {
            let idx = v.pages.iter().position(|b| b.is_active()).unwrap_or(0);
            let back = matches!(key, Key::Up | Key::ISO_Left_Tab);
            let next = (idx + if back { v.pages.len() - 1 } else { 1 }) % v.pages.len();
            v.pages[next].set_active(true);
            v.pages[next].grab_focus();
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
    });
    panel.window().add_controller(keys);
    let v = view.clone();
    panel.connect_hidden(move || {
        clear(&v.appearance);
        util::trim_heap();
    });
    panel
}

fn column(class: &str) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn label(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.).css_classes([class]).build()
}

fn action(glyph: &str, title: &str) -> gtk::Button {
    let line = gtk::Box::builder().spacing(9).halign(gtk::Align::Center).build();
    line.append(&util::icon(glyph));
    if !title.is_empty() {
        line.append(&label(title, "pref-caption"));
    }
    let button = gtk::Button::builder().child(&line).css_classes(["pref-action"]).build();
    util::set_pointer(&button);
    button
}

fn layout_name(layout: crate::style::Layout) -> &'static str {
    use crate::style::Layout::*;
    match layout {
        Split => t!("Three blocks on top"),
        Rail => t!("Bar on the left"),
        Bar => t!("Yamato bar"),
        Ii => t!("ii bar"),
    }
}

impl View {
    fn new(shell: &Shell) -> Self {
        let root = gtk::Box::builder().css_classes(["preferences"]).build();
        let nav = column("pref-nav");
        let head = gtk::Box::builder().spacing(9).css_classes(["pref-brand"]).build();
        head.append(&util::icon("tune"));
        head.append(&label(t!("Settings"), "pref-heading"));
        nav.append(&head);
        let body = column("pref-body");
        body.set_hexpand(true);
        let title = label(t!("Appearance"), "pref-heading");
        title.set_hexpand(true);
        let close = action("close", "");
        close.add_css_class("pref-close");
        close.set_tooltip_text(Some(t!("Close  ·  Esc")));
        let s = shell.clone();
        close.connect_clicked(move |_| {
            let _ = s.close_panel(NAME);
        });
        let line = gtk::Box::builder().css_classes(["pref-header"]).build();
        line.append(&title);
        line.append(&close);
        body.append(&line);
        let stack = gtk::Stack::builder()
            .hexpand(true)
            .vhomogeneous(false)
            .hhomogeneous(false)
            .transition_type(gtk::StackTransitionType::SlideUpDown)
            .transition_duration(215)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&stack)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        body.append(&scroll);
        let foot = gtk::Box::builder().spacing(10).css_classes(["pref-footer"]).build();
        let spacer = gtk::Box::builder().hexpand(true).build();
        let note = label("", "pref-note");
        note.set_hexpand(true);
        note.set_wrap(true);
        note.set_max_width_chars(40);
        note.set_visible(false);
        let save = action("check", t!("Apply"));
        save.add_css_class("pref-save");
        save.set_tooltip_text(Some(t!("Save changes  ·  Ctrl+S")));
        foot.append(&note);
        foot.append(&spacer);
        foot.append(&save);
        body.append(&foot);
        let appearance = column("pref-appearance");
        let mut pages: Vec<gtk::ToggleButton> = vec![];
        let mut inputs = Vec::new();
        let mut contents = vec![(t!("Appearance"), appearance.clone())];
        for (name, fields) in groups() {
            let page = column("pref-section");
            if name == t!("Weather") {
                page.append(&super::weather::preview(shell));
            }
            let pair = gtk::Box::builder().spacing(14).homogeneous(true).css_classes(["pref-pair"]).build();
            let mut opacity = None;
            for field in fields {
                let (widget, input) = if field.key == "rank_thresholds" {
                    previews::grades(shell)
                } else {
                    input(&field)
                };
                if field.key == "desktop_spectrum" && let Input::Switch(toggle) = &input {
                    page.prepend(&previews::music(shell, toggle));
                }
                if field.key == "clickthrough_opacity" && let Input::Range(scale) = &input {
                    opacity = Some(scale.adjustment());
                }
                if field.key == "darken_screen" && let (Some(value), Input::Switch(switch)) = (&opacity, &input) {
                    page.prepend(&previews::widgets(shell, value, switch));
                }
                if matches!(field.key, "from" | "to" | "lat" | "lon") {
                    if pair.parent().is_none() { page.append(&pair); }
                    let cell = column("pref-pair-cell");
                    let name = label(field.label, "pref-caption");
                    cell.append(&name);
                    cell.append(&widget);
                    pair.append(&cell);
                } else if matches!(field.kind, Kind::Modules | Kind::Ints) {
                    page.append(&widget);
                } else {
                    page.append(&row(field.label, field.hint, &widget));
                }
                input.watch(&save, &note);
                inputs.push((field, input));
            }
            contents.push((name, page));
        }
        let extra = column("pref-section");
        let file = action("folder_open", t!("Open"));
        file.connect_clicked(|_| {
            let path = config_path();
            if !path.exists() {
                let _ = util::write_atomic(&path, b"# yamato configuration\n");
            }
            if !util::is_test() {
                util::spawn_argv(&["xdg-open", &path.to_string_lossy()]);
            }
        });
        extra.append(&row(t!("Settings file"), t!("Open in an editor"), file.upcast_ref()));
        let restart = action("restart_alt", t!("Restart"));
        extra.append(&row(t!("Restart Yamato"), t!("Application windows stay open"), restart.upcast_ref()));
        contents.push((t!("Advanced"), extra));
        let icons =
            ["palette", "toolbar", "graphic_eq", "partly_cloudy_day", "dark_mode", "calendar_month", "widgets", "tune"];
        for (index, (name, content)) in contents.into_iter().enumerate() {
            let line = gtk::Box::builder().spacing(12).build();
            line.append(&util::icon(icons[index]));
            line.append(&label(name, "pref-nav-name"));
            let button = gtk::ToggleButton::builder().child(&line).css_classes(["pref-destination"]).build();
            util::set_pointer(&button);
            button.set_group(pages.first());
            let id = index.to_string();
            stack.add_named(&content, Some(&id));
            let (target, heading, scroll, foot) = (stack.clone(), title.clone(), scroll.clone(), foot.clone());
            button.connect_toggled(move |b| {
                if b.is_active() {
                    target.set_visible_child_name(&id);
                    heading.set_label(name);
                    scroll.vadjustment().set_value(0.);
                    foot.set_visible(index != 0 && index != 7);
                }
            });
            if index == 7 {
                let space = gtk::Box::new(gtk::Orientation::Vertical, 0);
                space.set_vexpand(true);
                nav.append(&space);
            }
            nav.append(&button);
            pages.push(button);
        }
        pages[0].set_active(true);
        root.append(&nav);
        root.append(&body);
        Self { root, scroll, appearance, pages, inputs, note, save, restart }
    }

    fn gallery(self: &Rc<Self>, shell: &Shell) {
        clear(&self.appearance);
        let style = shell.style();
        let meta = style.meta();
        let current = style.current();
        let active = active_image(shell);
        let album = super::wallpaper::collection(shell);
        let title = meta.title.trim_start_matches(&meta.emblem).trim();
        let hero = gtk::Overlay::builder().css_classes(["pref-cover"]).overflow(gtk::Overflow::Hidden).build();
        let posters = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(225).can_target(false).build();
        let saved = gtk::Overlay::new();
        posters.add_named(&saved, Some("saved"));
        hero.add_overlay(&posters);
        let cover = image();
        saved.add_overlay(&cover);
        if let Some(path) = active.as_ref() {
            load_image(shell, &cover, path.clone(), true);
            if !meta.live() {
                light_poster(shell, &posters, &saved, &cover, path);
            }
        }
        let shade = column("pref-gradient");
        let tag = label(layout_name(meta.layout()), "pref-layout");
        tag.set_valign(gtk::Align::End);
        tag.set_vexpand(true);
        shade.append(&tag);
        let line = gtk::Box::builder().spacing(10).build();
        let name = label(if title.is_empty() { &current } else { title }, "pref-name");
        name.set_hexpand(true);
        line.append(&name);
        let change = action("style", t!("Change style"));
        change.add_css_class("pref-change");
        let s = shell.clone();
        change.connect_clicked(move |_| {
            let _ = s.open_panel("styles");
        });
        line.append(&change);
        shade.append(&line);
        hero.add_overlay(&shade);
        self.appearance.append(&hero);
        let section = gtk::Box::builder().spacing(10).build();
        let wall = label(t!("Wallpaper"), "pref-subtitle");
        section.append(&wall);
        let detail = label("", "pref-hint");
        detail.set_hexpand(true);
        detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail.set_max_width_chars(1);
        section.append(&detail);
        if meta.has_live() {
            let live = action("motion_photos_on", t!("Live background"));
            super::power::set_class(&live, "current", meta.live());
            let (s, v) = (shell.clone(), Rc::downgrade(self));
            live.connect_clicked(move |_| {
                if s.run_command(&["background".into(), "live".into()]).is_ok()
                    && let Some(v) = v.upgrade()
                {
                    v.gallery(&s);
                }
            });
            section.append(&live);
        }
        let browse = action("photo_library", t!("Gallery"));
        let s = shell.clone();
        browse.connect_clicked(move |_| {
            let _ = s.open_panel("wallpaper");
        });
        section.append(&browse);
        self.appearance.append(&section);
        let prints = gtk::Box::builder().spacing(10).homogeneous(true).build();
        let mut files: Vec<_> = std::fs::read_dir(album)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|ext| matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "avif"))
            })
            .collect();
        files.sort();
        for (i, path) in files.into_iter().take(4).enumerate() {
            let preview = gtk::Overlay::builder().css_classes(["pref-swatch"]).overflow(gtk::Overflow::Hidden).build();
            let photo = image();
            preview.add_overlay(&photo);
            let progress = util::spinner();
            progress.set_visible(false);
            progress.add_css_class("pref-loading");
            preview.add_overlay(&progress);
            load_image(shell, &photo, path.clone(), false);
            let selected =
                !meta.live() && active.as_ref().is_some_and(|p| p.canonicalize().ok() == path.canonicalize().ok());
            let name = super::wallpaper::title(path.file_name().and_then(|s| s.to_str()).unwrap_or_default());
            let caption = label(name, "pref-print-name");
            caption.set_ellipsize(gtk::pango::EllipsizeMode::End);
            caption.set_max_width_chars(1);
            caption.set_xalign(0.5);
            let tile = column("pref-print");
            tile.append(&preview);
            tile.append(&caption);
            let button = gtk::Button::builder().child(&tile).css_classes(["pref-wall"]).hexpand(true).build();
            let key = if selected { "saved".to_owned() } else { i.to_string() };
            // Each large poster has its own full-resolution texture. A thumbnail
            // must never replace it when the album finishes loading.
            let poster = if selected {
                cover.clone()
            } else {
                let print = gtk::Overlay::new();
                let poster = image();
                print.add_overlay(&poster);
                light_poster(shell, &posters, &print, &poster, &path);
                posters.add_named(&print, Some(&key));
                poster
            };
            let hover = gtk::EventControllerMotion::new();
            let (view, ctl) = (posters.downgrade(), hover.downgrade());
            let hint = detail.downgrade();
            let motif = super::media::frequency::motif(&path);
            let about = motif.map_or_else(|| name.to_string(), |m| format!("{name} · {m}"));
            button.update_property(&[gtk::accessible::Property::Label(&about)]);
            let reveal = move || {
                if ctl.upgrade().is_some_and(|c| c.contains_pointer())
                    && let Some(view) = view.upgrade().filter(|v| v.is_mapped())
                {
                    view.set_visible_child_name(&key);
                    if let Some(label) = hint.upgrade() { label.set_label(&about); }
                }
            };
            let file = path.clone();
            let wait = progress.downgrade();
            hover.connect_enter(move |ctl, _, _| {
                let (ctl, poster, reveal) = (ctl.downgrade(), poster.downgrade(), reveal.clone());
                let (file, wait) = (file.clone(), wait.clone());
                glib::spawn_future_local(async move {
                    glib::timeout_future(std::time::Duration::from_millis(48)).await;
                    let Some(control) = ctl.upgrade().filter(|c| c.contains_pointer()) else { return };
                    let (Some(pic), Some(spinner)) = (poster.upgrade(), wait.upgrade()) else { return };
                    if !selected && pic.paintable().is_none() {
                        if spinner.is_visible() { return; }
                        spinner.set_visible(true);
                        let scale = control.widget().map_or(1, |w| w.scale_factor());
                        let pixels = gio::spawn_blocking(move || {
                            super::wallpaper::thumbs::backdrop(&file, 1152 * scale)
                        }).await;
                        spinner.set_visible(false);
                        let Ok(Some(pixels)) = pixels else { return };
                        pic.set_paintable(Some(&pixels.texture()));
                    }
                    reveal();
                });
            });
            button.add_controller(hover);
            if motif.is_some() {
                let visualizer = util::icon("graphic_eq");
                visualizer.set_halign(gtk::Align::Start);
                visualizer.set_valign(gtk::Align::End);
                visualizer.add_css_class("pref-wall-check");
                preview.add_overlay(&visualizer);
            }
            if selected {
                button.add_css_class("current");
                let check = util::icon("check");
                check.set_halign(gtk::Align::End);
                check.set_valign(gtk::Align::End);
                check.add_css_class("pref-wall-check");
                preview.add_overlay(&check);
            }
            util::set_pointer(&button);
            let (v, s) = (Rc::downgrade(self), shell.clone());
            let album = prints.downgrade();
            button.connect_clicked(move |_| {
                if selected { return; }
                let Some(album) = album.upgrade() else { return };
                let program = glib::home_dir().join(".local/bin/yamato-wallpaper");
                let proc = gio::Subprocess::newv(
                    &[program.as_os_str(), "set".as_ref(), path.as_os_str()],
                    gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
                );
                let Ok(proc) = proc else {
                    s.notify(t!("Wallpaper"), t!("Could not start the background change"));
                    return;
                };
                let spinner = progress.clone();
                spinner.set_visible(true);
                album.set_sensitive(false);
                let (v, s) = (v.clone(), s.clone());
                glib::spawn_future_local(async move {
                    let ok = proc.wait_check_future().await.is_ok();
                    spinner.set_visible(false);
                    album.set_sensitive(true);
                    if let Some(view) = v.upgrade()
                        && s.is_panel_open(NAME)
                        && album.is_mapped()
                    {
                        if ok {
                            view.gallery(&s);
                        } else {
                            s.notify(t!("Wallpaper"), t!("Could not change the background"));
                        }
                    }
                });
            });
            prints.append(&button);
        }
        let hover = gtk::EventControllerMotion::new();
        hover.connect_leave(move |_| {
            detail.set_label("");
            posters.set_visible_child_name("saved");
        });
        prints.add_controller(hover);
        self.appearance.append(&prints);
    }

    fn update_modules(&self, shell: &Shell) {
        use crate::style::Layout;
        let layout = shell.style().meta().layout();
        for (_, input) in &self.inputs {
            if let Input::Modules(modules) = input {
                let mut slot = 0;
                for (name, switch) in modules {
                    let show = match layout {
                        Layout::Bar => true,
                        Layout::Split => !matches!(
                            *name,
                            "style_badge" | "next_up" | "weather" | "rank" | "sidebar"
                        ),
                        Layout::Rail => !matches!(
                            *name,
                            "day" | "style_badge" | "title" | "next_up" | "tray" | "vpn" | "rank" | "sidebar"
                        ),
                        Layout::Ii => !matches!(*name, "day" | "next_up" | "battery" | "vpn" | "rank" | "sidebar"),
                    };
                    if let Some(row) = switch.parent() {
                        row.set_visible(show);
                        if show && let Some(grid) = row.parent().and_downcast::<gtk::Grid>() {
                            grid.remove(&row);
                            grid.attach(&row, slot % 2, slot / 2, 1, 1);
                            slot += 1;
                        }
                    }
                }
            }
        }
    }

    fn load(&self) -> Result<(), String> {
        let table = read_table(&config_path())?;
        for (field, input) in &self.inputs {
            let value = table.get(field.section).and_then(|t| t.get(field.key)).unwrap_or(&field.default);
            set(input, value);
        }
        Ok(())
    }

    /// Writes the form into config.toml; returns `(any_changed, bar_changed)`.
    fn store(&self, path: &Path) -> Result<(bool, bool), String> {
        let mut values = Vec::new();
        for (field, input) in &self.inputs {
            let val = get(field.kind, input).map_err(|e| format!("{}: {e}", field.label))?;
            validate(field, &val).map_err(|e| format!("{}: {e}", field.label))?;
            values.push((field, val));
        }
        let mut table = read_table(path)?;
        let mut changed = false;
        let mut bar_changed = false;
        for (field, value) in values {
            let c = apply(&mut table, field, value)?;
            changed |= c;
            if c && matches!(field.section, "bar" | "media") {
                bar_changed = true;
            }
        }
        if !changed {
            return Ok((false, false));
        }
        let text = toml::to_string(&table).map_err(|e| e.to_string())?;
        write(path, &text)?;
        Ok((true, bar_changed))
    }

    fn show_note(&self, text: &str, error: bool) {
        self.note.set_label(text);
        if error {
            self.note.add_css_class("error")
        } else {
            self.note.remove_css_class("error")
        }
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

/// Semantic bounds check before writing config.toml.
fn validate(field: &Field, value: &Value) -> Result<(), String> {
    match (field.section, field.key, value) {
        ("audio", "step", Value::Integer(n)) if !(1..=25).contains(n) => Err(t!("enter a value from 1 to 25").into()),
        ("audio", "max_volume", Value::Integer(n)) if !(50..=200).contains(n) => {
            Err(t!("enter a value from 50 to 200").into())
        }
        ("media", "max_chars", Value::Integer(n)) if !(8..=120).contains(n) => {
            Err(t!("enter a value from 8 to 120").into())
        }
        ("overlay", "clickthrough_opacity", Value::Float(x)) if !(0.0..=1.0).contains(x) => {
            Err(t!("enter a value from 0 to 1").into())
        }
        ("weather", "lat", Value::Float(x)) if !(-90.0..=90.0).contains(x) => {
            Err(t!("enter a value from -90 to 90").into())
        }
        ("weather", "lon", Value::Float(x)) if !(-180.0..=180.0).contains(x) => {
            Err(t!("enter a value from -180 to 180").into())
        }
        ("night", "temperature", Value::Integer(n)) if !(2000..=6500).contains(n) => {
            Err(t!("enter a value from 2000 to 6500 K").into())
        }
        ("night", "from" | "to", Value::String(s)) => {
            let ok = s
                .trim()
                .split_once(':')
                .is_some_and(|(h, m)| h.parse::<u32>().is_ok_and(|h| h < 24) && m.parse::<u32>().is_ok_and(|m| m < 60));
            if !ok { Err(t!("enter the time as HH:MM").into()) } else { Ok(()) }
        }
        ("pomodoro", "focus_min" | "break_min" | "long_break_min", Value::Integer(n)) if !(1..=180).contains(n) => {
            Err(t!("enter a value from 1 to 180 minutes").into())
        }
        ("agenda", "rank_thresholds", Value::Array(arr)) => {
            let nums: Vec<i64> = arr.iter().filter_map(Value::as_integer).collect();
            if nums.len() != 7 || nums[0] < 1 || nums[6] > i64::from(u32::MAX) || !nums.windows(2).all(|w| w[0] < w[1]) {
                return Err(t!("enter seven positive numbers in ascending order").into());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The old file to config.toml.bak, the new one written atomically via `util::write_atomic`.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    if path.exists() {
        std::fs::copy(path, path.with_extension("toml.bak")).map_err(err)?;
    }
    util::write_atomic(path, text.as_bytes()).map_err(err)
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

const MODULE_LABELS: [&str; 20] = [
    m!("My day"),
    m!("Style picker"),
    m!("Workspaces"),
    m!("Open windows"),
    m!("Time"),
    m!("Screen recording"),
    "AFK Update",
    m!("Next up"),
    m!("Music"),
    m!("Weather"),
    m!("Tray"),
    m!("System load"),
    m!("Keyboard layout"),
    "VPN",
    m!("Network"),
    m!("Volume"),
    m!("Battery"),
    m!("Notifications"),
    m!("Rank"),
    m!("Controls"),
];

fn input(field: &Field) -> (gtk::Widget, Input) {
    let range = match field.key {
        "step" => Some((1., 25., 1., "%")),
        "max_volume" => Some((50., 200., 1., "%")),
        "max_chars" => Some((8., 120., 1., "")),
        "clickthrough_opacity" => Some((0., 1., 0.01, "%")),
        "temperature" => Some((2000., 6500., 1., " K")),
        "focus_min" | "break_min" | "long_break_min" => Some((1., 180., 1., t!(" min"))),
        _ => None,
    };
    if let Some((from, to, step, unit)) = range {
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, from, to, step);
        if field.key == "temperature" { slider.add_css_class("warmth"); }
        slider.set_draw_value(false);
        slider.set_hexpand(true);
        slider.set_width_request(116);
        slider.update_property(&[gtk::accessible::Property::Label(field.label)]);
        let label = label("", "pref-amount");
        label.set_xalign(1.);
        let readout = label.clone();
        let update = move |s: &gtk::Scale| {
            let number = if to == 1. { s.value() * 100. } else { s.value() };
            readout.set_label(&format!("{number:.0}{unit}"));
        };
        update(&slider);
        slider.connect_value_changed(update);
        let line = gtk::Box::builder().spacing(12).hexpand(true).build();
        line.append(&slider);
        line.append(&label);
        return (line.upcast(), Input::Range(slider));
    }
    match field.kind {
        Kind::Bool => {
            let toggle = gtk::Switch::builder().valign(gtk::Align::Center).halign(gtk::Align::End).build();
            toggle.update_property(&[gtk::accessible::Property::Label(field.label)]);
            (toggle.clone().upcast(), Input::Switch(toggle))
        }
        Kind::Modules => {
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(12).row_spacing(4).build();
            let mut switches = Vec::new();
            for (i, name) in BAR_MODULES.into_iter().enumerate() {
                let toggle = gtk::Switch::builder().valign(gtk::Align::Center).build();
                let title = crate::i18n::tr(MODULE_LABELS[i]);
                toggle.update_property(&[gtk::accessible::Property::Label(title)]);
                let holder = gtk::Box::builder().spacing(8).css_classes(["pref-module"]).build();
                let caption = label(title, "pref-caption");
                caption.set_hexpand(true);
                holder.append(&caption);
                holder.append(&toggle);
                grid.attach(&holder, (i % 2) as i32, i as i32 / 2, 1, 1);
                switches.push((name, toggle));
            }
            (grid.upcast(), Input::Modules(switches))
        }
        _ => {
            let entry = gtk::Entry::builder().hexpand(true).width_chars(12).css_classes(["pref-entry"]).build();
            entry.update_property(&[gtk::accessible::Property::Label(field.label)]);
            let default = format(&field.default);
            if !default.is_empty() {
                entry.set_placeholder_text(Some(&default));
            }
            (entry.clone().upcast(), Input::Entry(entry))
        }
    }
}

impl Input {
    fn watch(&self, save: &gtk::Button, note: &gtk::Label) {
        let (save, note) = (save.downgrade(), note.downgrade());
        let dirty = move || {
            if let Some(b) = save.upgrade() {
                b.set_sensitive(true);
            }
            if let Some(note) = note.upgrade() {
                note.set_visible(false);
            }
        };
        match self {
            Self::Entry(e) => {
                e.connect_changed(move |_| dirty());
            }
            Self::Grades(entries) => {
                for entry in entries {
                    let update = dirty.clone();
                    entry.connect_changed(move |_| update());
                }
            }
            Self::Switch(b) => {
                b.connect_active_notify(move |_| dirty());
            }
            Self::Range(s) => {
                s.connect_value_changed(move |_| dirty());
            }
            Self::Modules(switches) => {
                for (_, b) in switches {
                    let update = dirty.clone();
                    b.connect_active_notify(move |_| update());
                }
            }
        }
    }
}

fn set(input: &Input, value: &Value) {
    match input {
        Input::Entry(entry) => entry.set_text(&format(value)),
        Input::Grades(entries) => {
            for (i, entry) in entries.iter().enumerate() {
                entry.set_text(&value.get(i).map(format).unwrap_or_default());
            }
        }
        Input::Switch(toggle) => toggle.set_active(value.as_bool().unwrap_or(false)),
        Input::Range(scale) => {
            scale.set_value(value.as_float().or_else(|| value.as_integer().map(|n| n as f64)).unwrap_or(0.))
        }
        Input::Modules(switches) => {
            let hidden = value.as_array().map(Vec::as_slice).unwrap_or_default();
            for &(name, ref toggle) in switches {
                toggle.set_active(!hidden.iter().any(|v| v.as_str() == Some(name)));
            }
        }
    }
}

fn get(kind: Kind, input: &Input) -> Result<Value, String> {
    match input {
        Input::Entry(entry) => parse(kind, &entry.text()),
        Input::Grades(entries) => Ok(Value::Array(entries.iter().map(|entry| {
            parse(Kind::Int, &entry.text())
        }).collect::<Result<_, _>>()?)),
        Input::Switch(toggle) => Ok(Value::Boolean(toggle.is_active())),
        Input::Range(scale) if kind == Kind::Float => Ok(Value::Float((scale.value() * 100.).round() / 100.)),
        Input::Range(scale) => Ok(Value::Integer(scale.value().round() as i64)),
        Input::Modules(switches) => Ok(Value::Array(
            switches
                .iter()
                .filter(|(_, toggle)| !toggle.is_active())
                .map(|(name, _)| Value::String(name.to_string()))
                .collect(),
        )),
    }
}

fn row(title: &str, hint: &str, widget: &gtk::Widget) -> gtk::Box {
    let names = column("pref-labels");
    names.set_valign(gtk::Align::Center);
    let name = label(title, "pref-caption");
    name.set_wrap(true);
    name.set_max_width_chars(24);
    names.append(&name);
    if !hint.is_empty() {
        let sub = label(hint, "pref-hint");
        sub.set_wrap(true);
        sub.set_max_width_chars(26);
        names.append(&sub);
    }
    let row = gtk::Box::builder().spacing(20).css_classes(["pref-row"]).build();
    row.append(&names);
    widget.set_hexpand(true);
    widget.set_valign(gtk::Align::Center);
    if widget.is::<gtk::Button>() {
        widget.set_halign(gtk::Align::End);
    }
    row.append(widget);
    row
}

fn active_image(shell: &Shell) -> Option<PathBuf> {
    let meta = shell.style().meta();
    if meta.live() { return meta.background(); }
    let output = shell.focused_monitor().and_then(|m| m.connector());
    crate::style::displayed_image(output.as_deref()).or_else(|| meta.background())
}

fn light_poster(shell: &Shell, stack: &gtk::Stack, frame: &gtk::Overlay, picture: &gtk::Picture, path: &Path) {
    if !super::media::frequency::matches(path) { return; }
    let effect = super::media::frequency::preview(shell, path, gtk::ContentFit::Cover);
    effect.set_visible(false);
    frame.add_overlay(&effect);

    // A crossfade maps both posters. Wait until the choice settles before
    // decoding its light mask or attaching a second frame callback.
    let (page, photo, pages) = (frame.downgrade(), picture.downgrade(), stack.downgrade());
    let refresh = move || {
        let (Some(stack), Some(page), Some(photo)) = (pages.upgrade(), page.upgrade(), photo.upgrade()) else { return };
        let selected = stack.visible_child().as_ref() == Some(page.upcast_ref());
        effect.set_visible(selected && !stack.is_transition_running() && photo.paintable().is_some());
    };
    let update = refresh.clone();
    picture.connect_paintable_notify(move |_| update());
    let update = refresh.clone();
    stack.connect_transition_running_notify(move |_| update());
    refresh();
    stack.connect_visible_child_notify(move |_| { glib::idle_add_local_once(refresh.clone()); });
}

fn image() -> gtk::Picture {
    gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_target(false)
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .build()
}

fn load_image(shell: &Shell, widget: &gtk::Picture, path: PathBuf, wide: bool) {
    let scale = shell.focused_monitor().map_or(1, |m| m.scale_factor().clamp(1, 3));
    if !wide && let Some(thumb) = super::wallpaper::poster(shell, &path, scale == 1) {
        widget.set_paintable(Some(&thumb));
        return;
    }
    let weak = widget.downgrade();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            if wide {
                super::wallpaper::thumbs::backdrop(&path, 1152 * scale)
            } else {
                super::wallpaper::thumbs::preview(&path, true)
            }
        })
        .await;
        if let Ok(Some(pixels)) = result
            && let Some(widget) = weak.upgrade()
        {
            widget.set_paintable(Some(&pixels.texture()));
        }
    });
}

/// An entry's text as the kind's TOML value.
fn parse(kind: Kind, text: &str) -> Result<Value, String> {
    let text = text.trim();
    let items = || text.split(',').map(str::trim).filter(|s| !s.is_empty());
    Ok(match kind {
        Kind::Int => Value::Integer(text.parse().map_err(|_| t!("`{}` is not a whole number", text))?),
        Kind::Float => {
            let n: f64 = text.replace(',', ".").parse().map_err(|_| t!("`{}` is not a number", text))?;
            Value::Float(n)
        }
        Kind::Strings => Value::Array(items().map(|s| Value::String(s.to_owned())).collect()),
        Kind::Ints => Value::Array(
            items()
                .map(|s| s.parse().map(Value::Integer).map_err(|_| t!("`{}` is not a whole number", s)))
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
        // Layout now belongs to the theme. Keep the legacy local key untouched.
        assert_eq!(table["bar"]["layout"], Value::String("ii".into()));
        assert_eq!(apply(&mut table, &step, step.default.clone()), Ok(true));
        assert_eq!(table["audio"]["step"], step.default);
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

    #[test]
    fn validates_numeric_bounds() {
        assert!(validate(&field("step"), &Value::Integer(0)).is_err());
        assert!(validate(&field("step"), &Value::Integer(5)).is_ok());
        assert!(validate(&field("max_volume"), &Value::Integer(500)).is_err());
        assert!(validate(&field("max_volume"), &Value::Integer(150)).is_ok());
        assert!(validate(&field("clickthrough_opacity"), &Value::Float(1.5)).is_err());
        assert!(validate(&field("lat"), &Value::Float(95.0)).is_err());
        assert!(validate(&field("rank_thresholds"), &Value::Array(vec![Value::Integer(1); 7])).is_err());
        assert!(validate(&field("rank_thresholds"), &field("rank_thresholds").default).is_ok());
        let large = parse(Kind::Ints, "1,2,3,4,5,6,4294967296").unwrap();
        assert!(validate(&field("rank_thresholds"), &large).is_err());
    }
}
