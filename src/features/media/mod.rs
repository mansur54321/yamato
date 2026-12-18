//! Now playing: the MPRIS bar module and the media panel (album art, a cava
//! spectrum, seek bar, transport buttons, one chip per player when there are several).

pub(super) mod art;
mod cava;
pub(super) mod frequency;
pub mod mpris;
pub(super) mod seek;
pub(super) mod vinyl;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, glib, pango, prelude::*};
use serde::Deserialize;

use gtk4_layer_shell::{Edge, LayerShell};

use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::widgets::Reveal;
use crate::{config, util};
use mpris::{Media, Player, Status};
use seek::SeekBar;

/// Art is decoded at twice the default box size so it stays sharp when scaled.
const ART_PX: i32 = 168;
const SEEK_STEP_US: i64 = 5_000_000;
const PREV: &str = "▕◀";
const PLAY: &str = "▶";
const PAUSE: &str = "❚❚";
const NEXT: &str = "▶▏";
/// ii's MediaControls: 440 px wide, left edge at half the screen minus half the OSD
/// (180 px) and the card itself.
const II_WIDTH: i32 = 440;
const II_OSD_WIDTH: i32 = 180;

#[derive(Deserialize)]
#[serde(default)]
struct Config {
    /// Bar text width in characters before it is ellipsized.
    max_chars: i32,
    desktop_spectrum: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { max_chars: 40, desktop_spectrum: true }
    }
}

pub fn init(shell: &Shell) {
    let media = Media::new();
    shell.provide(media.clone());
    let m_panel = media.clone();
    shell.register_panel("media", move |shell| build_panel(shell, &m_panel));
    shell.register_command(
        "media",
        "[play-pause|next|prev|status|spectrum]  control or inspect the active MPRIS player",
        move |_, args| match args.first().map(String::as_str) {
            None | Some("status") => match media.active() {
                Some(p) => Ok(format!("{:?} · {}", p.status, now_playing_text(&p.artist, &p.title))),
                None => Ok("no player".into()),
            },
            Some("play-pause" | "toggle") => {
                media.play_pause();
                Ok(String::new())
            }
            Some("next") => {
                media.next();
                Ok(String::new())
            }
            Some("prev" | "previous") => {
                media.previous();
                Ok(String::new())
            }
            Some("spectrum") => Ok(cava::spectrum()),
            Some(other) => Err(format!("unknown `media {other}`, try play-pause|next|prev|status")),
        },
    );
}

pub(super) fn show_spectrum() -> bool {
    config::section::<Config>("media").desktop_spectrum
}

/// Keep the desktop spectrum attached to the lifetime of the player card.
/// Mapping a second view subscribes it to the same analyser.
pub(super) fn add_spectrum(
    shell: &Shell, container: &gtk::Box, media: &Rc<Media>, seek: Option<&SeekBar>, enabled: bool,
) -> bool {
    if !enabled || glib::find_program_in_path("cava").is_none() {
        if let Some(bar) = seek { container.append(bar); }
        return false;
    }
    let cava = cava::Cava::new();
    cava.observe_desktop(shell);
    cava.widget().add_css_class("desk-spectrum");
    if let Some(bar) = seek {
        container.append(&cava.seek_track(bar));
    } else {
        container.append(cava.widget());
    }
    let weak = Rc::downgrade(&cava);
    let update = move |m: &Media| {
        let Some(cava) = weak.upgrade() else { return glib::ControlFlow::Break };
        cava.set_running(m.active().is_some_and(|p| p.status == Status::Playing && !p.title.is_empty()));
        glib::ControlFlow::Continue
    };
    update(media);
    media.connect_changed(update);
    container.connect_destroy(move |_| cava.set_running(false));
    true
}

pub(super) fn output_meter(shell: &Shell) -> gtk::Widget {
    let slot = gtk::Box::builder().halign(gtk::Align::End).valign(gtk::Align::Center).build();
    let view = cava::Cava::new();
    view.widget().add_css_class("mixer-spectrum");
    view.widget().set_opacity(0.);
    view.widget().set_hexpand(false);
    slot.append(view.widget());
    frequency::listen(shell, &view);
    slot.connect_destroy(move |_| view.set_running(false));
    slot.upcast()
}

pub(super) fn equalizer(slot: &gtk::Stack) -> bool {
    if !show_spectrum() || glib::find_program_in_path("cava").is_none() {
        return false;
    }
    let view = cava::Cava::new();
    view.widget().add_css_class("mi-eq");
    view.widget().set_hexpand(false);
    view.widget().set_valign(gtk::Align::Center);
    slot.add_named(view.widget(), Some("sound"));
    view.set_running(true);
    slot.connect_destroy(move |_| view.set_running(false));
    true
}

pub(super) fn title_width() -> i32 {
    config::section::<Config>("media").max_chars.clamp(8, 120)
}

/// "artist — title", or just the title.
fn now_playing_text(artist: &str, title: &str) -> String {
    if artist.is_empty() { title.to_owned() } else { format!("{artist} — {title}") }
}

/// m:ss, or h:mm:ss from an hour on.
pub(super) fn fmt_time(us: i64) -> String {
    let secs = us.max(0) / 1_000_000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn media(shell: &Shell, monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(media) = shell.get::<Media>() else {
        return util::placeholder("media");
    };
    let cfg: Config = config::section("media");
    let glyph = gtk::Label::builder().label("曲").css_classes(["media-glyph", "display", "dim"]).build();
    let text = gtk::Label::builder()
        .css_classes(["media-text"])
        .max_width_chars(cfg.max_chars.clamp(1, match monitor.geometry().width() {
            1880.. => i32::MAX, 1440.. => 25, 1280.. => 18, _ => 10,
        }))
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .build();
    let root = gtk::Box::builder().css_classes(["module", "media"]).visible(false).build();
    root.append(&glyph);
    root.append(&text);
    shell.anchor_panel("media", &root);
    util::set_pointer(&root);
    let t_cfg = text.downgrade();
    config::connect_changed(move || {
        let Some(text) = t_cfg.upgrade() else { return glib::ControlFlow::Break };
        let cfg: Config = config::section("media");
        text.set_max_width_chars(cfg.max_chars.max(1));
        glib::ControlFlow::Continue
    });

    // On press: the press takes keyboard focus from an open panel, which closes it before
    // the release, so toggling on release would open it again.
    let click = gtk::GestureClick::builder().button(0).build();
    let (shell, player) = (shell.clone(), media.clone());
    click.connect_pressed(move |gesture, _, _, _| match gesture.current_button() {
        1 => {
            if let Err(e) = shell.toggle_panel("media") {
                log::warn!("media: {e}");
            }
        }
        2 => player.play_pause(),
        3 => player.next(),
        8 => player.previous(),
        9 => player.next(),
        _ => {}
    });
    root.add_controller(click);

    update_bar(&root, &glyph, &text, &media);
    media.connect_changed(glib::clone!(
        #[weak]
        root,
        #[weak]
        glyph,
        #[weak]
        text,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |media: &Media| {
            update_bar(&root, &glyph, &text, media);
            glib::ControlFlow::Continue
        }
    ));
    root.upcast()
}

fn update_bar(root: &gtk::Box, glyph: &gtk::Label, text: &gtk::Label, media: &Media) {
    let Some(player) = media.active().filter(|p| !p.title.is_empty()) else {
        if root.is_visible() {
            root.set_visible(false);
        }
        return;
    };
    let line = now_playing_text(&player.artist, &player.title);
    if text.label() != line {
        text.set_label(&line);
        root.set_tooltip_text(Some(&line));
    }
    let playing = player.status == Status::Playing;
    if playing != glyph.has_css_class("accent") {
        let state = if playing { "accent" } else { "dim" };
        glyph.set_css_classes(&["media-glyph", "display", state]);
    }
    if !root.is_visible() {
        root.set_visible(true);
    }
}

fn build_panel(shell: &Shell, media: &Rc<Media>) -> Panel {
    let ii = shell.style().meta().layout() == crate::style::Layout::Ii;
    let studio = !ii;
    let view = View::new(media.clone(), ii, studio, shell);
    let placement = if ii { Placement::TopLeft } else { Placement::TopRight };
    let panel = Panel::new(shell, "media", placement, Reveal::Down, &view.root);
    let window = panel.window().clone();

    // Capture phase: Space and the arrows control playback even when a button has
    // focus; Tab still moves between the controls.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s = shell.clone();
    let weak = Rc::downgrade(&view);
    keys.connect_key_pressed(move |_, key, _, state| {
        let modifiers = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
        let Some(view) = weak.upgrade().filter(|_| !state.intersects(modifiers)) else {
            return glib::Propagation::Proceed;
        };
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        match key {
            gdk::Key::space => view.media.play_pause(),
            gdk::Key::Left if shift => view.media.previous(),
            gdk::Key::Right if shift => view.media.next(),
            gdk::Key::Left => view.media.seek_by(-SEEK_STEP_US),
            gdk::Key::Right => view.media.seek_by(SEEK_STEP_US),
            gdk::Key::Down if studio && !shift => {
                let _ = s.close_panel("media");
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    panel.window().add_controller(keys);

    let weak = Rc::downgrade(&view);
    media.connect_changed(move |_| {
        let Some(view) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if view.open.get() {
            view.refresh();
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&view);
    panel.connect_closed(move || {
        if let Some(view) = weak.upgrade() {
            view.open.set(false);
            view.cancel_tick();
            view.cava.set_running(false);
        }
    });
    let weak = Rc::downgrade(&view);
    panel.connect_hidden(move || {
        if let Some(view) = weak.upgrade() {
            view.art_generation.set(view.art_generation.get() + 1);
            view.art_url.borrow_mut().clear();
            view.show_art(None);
            util::trim_heap();
        }
    });
    // The panel keeps the view alive through this handler.
    panel.connect_opened(move || {
        if view.ii {
            ii_place(&window);
        }
        view.open.set(true);
        // Retry art that failed (offline, timeout) only here: refresh runs on every
        // player signal, and a broken URL would start a download each time.
        if view.art_failed.replace(false) {
            view.art_url.borrow_mut().clear();
        }
        view.refresh();
        if view.play.is_sensitive() {
            view.play.grab_focus();
        }
    });
    panel
}

/// Puts the ii card where ii puts it: left of the screen's centre, under the bar.
fn ii_place(window: &gtk::Window) {
    let monitor = window
        .monitor()
        .or_else(|| gdk::Display::default()?.monitors().item(0)?.downcast().ok());
    if let Some(monitor) = monitor {
        let left = monitor.geometry().width() / 2 - II_OSD_WIDTH / 2 - II_WIDTH;
        window.set_margin(Edge::Left, left.max(0));
    }
}

struct Chip {
    bus_name: String,
    label: gtk::Label,
    button: gtk::Button,
}

struct View {
    media: Rc<Media>,
    /// quickshell ii's card: blurred art behind, Material icons on the buttons.
    ii: bool,
    studio: bool,
    /// The blurred copy of the art behind an ii card.
    backdrop: Option<gtk::Picture>,
    root: gtk::Box,
    open: Cell<bool>,
    header: gtk::Label,
    body: gtk::Box,
    empty: gtk::Label,
    art_glyph: gtk::Label,
    vinyl: Option<vinyl::Vinyl>,
    picture: gtk::Picture,
    title: gtk::Label,
    artist: gtk::Label,
    album: gtk::Label,
    seek: SeekBar,
    cava: Rc<cava::Cava>,
    spectrum: gtk::Revealer,
    /// The elapsed label follows the pointer while the seek bar is dragged.
    previewing: Cell<bool>,
    elapsed: gtk::Label,
    total: gtk::Label,
    prev: gtk::Button,
    play: gtk::Button,
    next: gtk::Button,
    shuffle: gtk::Button,
    loop_btn: gtk::Button,
    chips: gtk::Box,
    chip_list: RefCell<Vec<Chip>>,
    art_url: RefCell<String>,
    art_generation: Cell<u64>,
    /// The current art failed to load; the next panel open retries it.
    art_failed: Cell<bool>,
    tick: RefCell<Option<glib::SourceId>>,
}

fn text_label(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().xalign(0.0).build();
    label.set_css_classes(classes);
    label
}

fn vbox(class: &str) -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes([class])
        .build()
}

fn set_optional(label: &gtk::Label, text: &str) {
    label.set_label(text);
    label.set_visible(!text.is_empty());
}

impl View {
    fn new(media: Rc<Media>, ii: bool, studio: bool, shell: &Shell) -> Rc<Self> {
        let header = text_label(&["section-title"]);
        header.set_visible(!ii && !studio);

        let art_glyph = gtk::Label::builder()
            .label("曲")
            .css_classes(["media-art-glyph", "display"])
            .build();
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .build();
        // The picture is an overlay so the CSS box size, not the image, sets the size.
        let art = gtk::Overlay::builder()
            .css_classes(["media-art"])
            .valign(gtk::Align::Start)
            .child(&art_glyph)
            .build();
        let vinyl = if studio {
            art_glyph.set_visible(false);
            let record = vinyl::Vinyl::new(&picture);
            record.add_css_class("full");
            art.add_overlay(&record);
            Some(record)
        } else {
            art.add_overlay(&picture);
            None
        };
        art.set_overflow(gtk::Overflow::Hidden);
        art.set_tooltip_text(Some("Открыть приложение плеера"));
        util::set_pointer(&art);
        let raise_click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let m_raise = media.clone();
        raise_click.connect_released(move |_, _, _, _| m_raise.raise());
        art.add_controller(raise_click);

        let title = text_label(&["media-title", "display"]);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_wrap(true);
        title.set_wrap_mode(pango::WrapMode::WordChar);
        title.set_lines(2);
        if ii || studio {
            title.set_max_width_chars(1);
            title.set_hexpand(true);
        } else {
            title.set_max_width_chars(24);
        }
        let artist = text_label(&["media-artist"]);
        let album = text_label(&["media-album", "dim"]);
        for label in [&artist, &album] {
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_max_width_chars(if ii || studio { 1 } else { 28 });
            label.set_single_line_mode(true);
        }
        let info = vbox("media-info");
        info.set_valign(gtk::Align::Center);
        info.set_hexpand(true);
        info.append(&title);
        info.append(&artist);
        info.append(&album);
        let head = gtk::Box::builder().css_classes(["media-head"]).build();
        head.append(&art);

        let seek = SeekBar::new();
        seek.set_hexpand(true);
        let cava = cava::Cava::new();
        let spectrum = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(if studio { 0 } else { 155 })
            .child(cava.widget())
            .build();
        let elapsed = text_label(&["media-time", "pixel"]);
        let total = text_label(&["media-time", "pixel", "dim"]);
        total.set_hexpand(true);
        total.set_xalign(1.0);
        let times = gtk::Box::builder().css_classes(["media-times"]).build();
        times.append(&elapsed);
        times.append(&total);

        let button = |glyph: &str, icon: &str, class: &str, tip: &str| {
            let button = gtk::Button::builder().css_classes(["icon-button", class]).build();
            // ii has no tooltips here, and one over ⏭ would swallow the next click.
            if !ii {
                button.set_tooltip_text(Some(tip));
            }
            if ii || studio {
                let icon = util::icon(icon);
                icon.add_css_class("fill");
                button.set_child(Some(&icon));
            } else {
                button.set_label(glyph);
            }
            button
        };
        let shuffle = button("⇄", "shuffle", "media-shuffle", "Перемешать");
        let prev = button(PREV, "skip_previous", "media-prev", "Предыдущий трек");
        let play = button(PLAY, "play_arrow", "media-play", "Воспроизвести");
        let next = button(NEXT, "skip_next", "media-next", "Следующий трек");
        let loop_btn = button("↻", "repeat", "media-loop", "Повтор");
        shuffle.set_visible(false);
        loop_btn.set_visible(false);
        for b in [&shuffle, &prev, &play, &next, &loop_btn] {
            util::set_pointer(b);
        }
        let controls = gtk::Box::builder()
            .css_classes(["media-controls"])
            .halign(gtk::Align::Center)
            .build();

        let chips = gtk::Box::builder()
            .css_classes(["media-players"])
            .halign(gtk::Align::Center)
            .visible(false)
            .build();

        let body = vbox("media-body");
        let mut backdrop = None;
        if studio {
            art.add_css_class("studio-cover");
            art.set_valign(gtk::Align::Center);
            let top = gtk::Box::builder().css_classes(["studio-caption"]).spacing(8).build();
            top.append(&info);
            let close = gtk::Button::builder().css_classes(["studio-close"]).child(&util::icon("keyboard_arrow_down"))
                .tooltip_text("Свернуть").valign(gtk::Align::Start).halign(gtk::Align::End).build();
            util::set_pointer(&close);
            let s = shell.clone();
            close.connect_clicked(move |_| { let _ = s.close_panel("media"); });
            top.append(&close);
            let details = vbox("studio-details");
            details.set_valign(gtk::Align::Center);
            details.set_hexpand(true);
            times.remove(&elapsed);
            times.remove(&total);
            total.set_hexpand(false);
            seek.set_valign(gtk::Align::Center);
            let line = gtk::Box::builder().css_classes(["studio-seek"]).spacing(8).build();
            line.append(&elapsed);
            line.append(&seek);
            line.append(&total);
            for b in [&shuffle, &prev, &play, &next, &loop_btn] { controls.append(b); }
            details.append(&top);
            details.append(&spectrum);
            details.append(&line);
            details.append(&controls);
            head.append(&details);
            let background = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover)
                .can_shrink(true).css_classes(["studio-backdrop"]).build();
            let face = gtk::Overlay::builder().css_classes(["studio-card"])
                .overflow(gtk::Overflow::Hidden).build();
            face.add_overlay(&background);
            face.add_overlay(&head);
            face.set_measure_overlay(&head, true);
            body.append(&face);
            body.append(&chips);
            backdrop = Some(background);
        } else if ii {
            // Art | title, artist, album; under them the spectrum, the seek bar
            // between the times and ⏮ ⏯ ⏭, all over the blurred art.
            art_glyph.set_label("");
            times.remove(&elapsed);
            times.remove(&total);
            total.set_hexpand(false);
            total.set_css_classes(&["media-time"]);
            elapsed.set_css_classes(&["media-time"]);
            seek.set_valign(gtk::Align::Center);
            let slider = gtk::Box::builder().css_classes(["ii-media-slider"]).build();
            slider.append(&elapsed);
            slider.append(&seek);
            slider.append(&total);
            controls.append(&shuffle);
            controls.append(&prev);
            controls.append(&play);
            controls.append(&next);
            controls.append(&loop_btn);
            head.append(&info);
            let content = vbox("ii-media-content");
            for part in [head.upcast_ref::<gtk::Widget>(), spectrum.upcast_ref(), slider.upcast_ref(), controls.upcast_ref()] {
                content.append(part);
            }

            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Cover)
                .can_shrink(true)
                .css_classes(["ii-media-backdrop"])
                .build();
            // The square art must not force the wide ii controls to be square.
            let card = gtk::Overlay::builder().css_classes(["ii-media-card"]).build();
            card.set_overflow(gtk::Overflow::Hidden);
            card.add_overlay(&picture);
            card.add_overlay(&gtk::Box::builder().css_classes(["ii-media-shade"]).build());
            card.add_overlay(&content);
            card.set_measure_overlay(&content, true);
            body.append(&card);
            body.append(&chips);
            backdrop = Some(picture);
        } else {
            head.append(&info);
            controls.append(&shuffle);
            controls.append(&prev);
            controls.append(&play);
            controls.append(&next);
            controls.append(&loop_btn);
            for part in [head.upcast_ref::<gtk::Widget>(), spectrum.upcast_ref(), seek.upcast_ref(), times.upcast_ref(), controls.upcast_ref(), chips.upcast_ref()] {
                body.append(part);
            }
        }
        let empty = gtk::Label::builder()
            .label("Включи музыку или видео, чтобы управлять воспроизведением")
            .wrap(true).max_width_chars(38).justify(gtk::Justification::Center)
            .css_classes(["media-empty", "dim"])
            .build();
        let root = vbox("media-panel");
        root.append(&header);
        root.append(&body);
        root.append(&empty);

        if ii {
            root.add_css_class("ii-media");
        }
        if studio { root.add_css_class("studio"); }
        let view = Rc::new(View {
            media,
            ii,
            studio,
            backdrop,
            root,
            open: Cell::new(false),
            header,
            body,
            empty,
            art_glyph,
            vinyl,
            picture,
            title,
            artist,
            album,
            seek,
            spectrum,
            cava,
            previewing: Cell::new(false),
            elapsed,
            total,
            prev,
            play,
            next,
            shuffle,
            loop_btn,
            chips,
            chip_list: RefCell::new(Vec::new()),
            art_url: RefCell::new(String::new()),
            art_generation: Cell::new(0),
            art_failed: Cell::new(false),
            tick: RefCell::new(None),
        });
        view.connect_controls();
        view
    }

    fn connect_controls(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.shuffle.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.toggle_shuffle();
            }
        });
        let weak = Rc::downgrade(self);
        self.loop_btn.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.cycle_loop();
            }
        });
        let weak = Rc::downgrade(self);
        self.prev.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.previous();
            }
        });
        let weak = Rc::downgrade(self);
        self.play.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.play_pause();
            }
        });
        let weak = Rc::downgrade(self);
        self.next.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.next();
            }
        });
        let weak = Rc::downgrade(self);
        self.seek.connect_preview(move |fraction| {
            let Some(view) = weak.upgrade() else { return };
            view.previewing.set(fraction.is_some());
            if let Some(f) = fraction
                && let Some(player) = view.media.active()
            {
                view.elapsed.set_label(&fmt_time((f * player.length_us as f64) as i64));
            }
        });
        let weak = Rc::downgrade(self);
        self.seek.connect_seek(move |fraction| {
            if let Some(view) = weak.upgrade()
                && let Some(player) = view.media.active()
            {
                view.media.set_position((fraction * player.length_us as f64) as i64);
                // No position to seek from: put back "--:--" instead of the dragged time.
                if !player.position_known() {
                    view.show_position(&player);
                }
            }
        });
    }

    fn refresh(self: &Rc<Self>) {
        let players = self.media.players();
        let active = self.media.active();
        self.update_chips(&players, active.as_ref());
        let Some(player) = active else {
            self.header.set_label("再生 · PLAYER");
            self.body.set_visible(false);
            self.empty.set_visible(true);
            self.set_art("");
            if let Some(record) = &self.vinyl { record.set_playing(false); }
            self.cancel_tick();
            self.cava.set_running(false);
            return;
        };
        self.header.set_label(&format!("再生 · {}", player.name().to_uppercase()));
        self.body.set_visible(true);
        self.empty.set_visible(false);
        self.title.set_label(if player.title.is_empty() { player.name() } else { &player.title });
        self.title.set_tooltip_text((!player.title.is_empty()).then_some(player.title.as_str()));
        set_optional(&self.artist, &player.artist);
        set_optional(&self.album, &player.album);

        let playing = player.status == Status::Playing;
        if let Some(record) = &self.vinyl { record.set_playing(playing); }
        if let Some(icon) = self.play.child().and_downcast::<gtk::Label>().filter(|_| self.ii || self.studio) {
            icon.set_label(if playing { "pause" } else { "play_arrow" });
        } else {
            self.play.set_label(if playing { PAUSE } else { PLAY });
        }
        // The pause bars read better in the mono face; ii's button changes shape.
        let class = if self.ii || self.studio { "playing" } else { "mono" };
        if playing {
            self.play.add_css_class(class);
        } else {
            self.play.remove_css_class(class);
        }
        if !self.ii {
            self.play.set_tooltip_text(Some(if playing { "Пауза" } else { "Воспроизвести" }));
        }
        self.spectrum.set_reveal_child((playing || self.studio) && self.cava.widget().is_visible());
        self.cava.set_running(self.open.get() && playing);
        self.play.set_sensitive(if playing { player.can_pause } else { player.can_play });
        self.prev.set_sensitive(player.can_prev);
        self.next.set_sensitive(player.can_next);
        self.shuffle.set_visible(player.shuffle.is_some());
        if let Some(on) = player.shuffle {
            if on { self.shuffle.add_css_class("accent") } else { self.shuffle.remove_css_class("accent") }
        }
        self.loop_btn.set_visible(player.loop_status.is_some());
        if let Some(mode) = player.loop_status.as_deref() {
            let active = mode != "None";
            if active { self.loop_btn.add_css_class("accent") } else { self.loop_btn.remove_css_class("accent") }
            if !self.ii && !self.studio {
                self.loop_btn.set_label(if mode == "Track" { "↻1" } else { "↻" });
            } else if let Some(lbl) = self.loop_btn.child().and_downcast::<gtk::Label>() {
                lbl.set_label(if mode == "Track" { "repeat_one" } else { "repeat" });
            }
        }
        self.seek.set_sensitive(player.can_seek && player.length_us > 0);
        let total = if player.length_us > 0 { fmt_time(player.length_us) } else { "--:--".to_owned() };
        self.total.set_label(&total);
        self.show_position(&player);
        self.set_art(&player.art_url);
        self.schedule_tick(&player);
    }

    fn show_position(&self, player: &Player) {
        if self.previewing.get() {
            return;
        }
        if !player.position_known() {
            self.elapsed.set_label("--:--");
            self.seek.set_fraction(0.0);
            return;
        }
        let position = player.position();
        self.elapsed.set_label(&fmt_time(position));
        let fraction = if player.length_us > 0 { position as f64 / player.length_us as f64 } else { 0.0 };
        self.seek.set_fraction(fraction);
    }

    /// Wakes up just after the next whole second of playback.
    fn schedule_tick(self: &Rc<Self>, player: &Player) {
        self.cancel_tick();
        if !self.open.get() || player.status != Status::Playing || !player.position_known() {
            return;
        }
        let into_second = player.position().rem_euclid(1_000_000);
        let rate = if player.rate.is_finite() { player.rate.clamp(0.01, 16.0) } else { 1.0 };
        let wait_us = (1_000_000 - into_second) as f64 / rate + 5_000.0;
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_micros(wait_us as u64), move || {
            let Some(view) = weak.upgrade() else { return };
            view.tick.take();
            if let Some(player) = view.media.active() {
                view.show_position(&player);
                view.schedule_tick(&player);
            }
        });
        *self.tick.borrow_mut() = Some(id);
    }

    fn cancel_tick(&self) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
    }

    /// Loads new art in the background; the old picture stays until it arrives.
    fn set_art(self: &Rc<Self>, url: &str) {
        if *self.art_url.borrow() == url {
            return;
        }
        url.clone_into(&mut self.art_url.borrow_mut());
        let generation = self.art_generation.get() + 1;
        self.art_generation.set(generation);
        self.art_failed.set(false);
        if url.is_empty() {
            self.show_art(None);
            return;
        }
        let weak = Rc::downgrade(self);
        art::load(url, if self.studio { 448 } else { ART_PX }, move |textures| {
            if let Some(view) = weak.upgrade()
                && view.art_generation.get() == generation
            {
                view.art_failed.set(textures.is_none());
                view.show_art(textures);
            }
        });
    }

    fn show_art(&self, textures: Option<(gdk::Texture, gdk::Texture)>) {
        self.art_glyph.set_visible(textures.is_none() && !self.studio);
        if let Some(record) = &self.vinyl { record.set_loaded(textures.is_some()); }
        let (sharp, blurred) = match textures {
            Some((s, b)) => (Some(s), Some(b)),
            None => (None, None),
        };
        self.picture.set_paintable(sharp.as_ref());
        if let Some(backdrop) = &self.backdrop {
            backdrop.set_paintable(blurred.as_ref());
        }
    }

    fn update_chips(self: &Rc<Self>, players: &[Player], active: Option<&Player>) {
        let same = {
            let list = self.chip_list.borrow();
            list.len() == players.len()
                && list.iter().zip(players).all(|(c, p)| c.bus_name == p.bus_name)
        };
        if !same {
            for chip in self.chip_list.take() {
                self.chips.remove(&chip.button);
            }
            let list = players.iter().map(|p| self.chip(p)).collect();
            *self.chip_list.borrow_mut() = list;
        }
        self.chips.set_visible(players.len() > 1);
        for (chip, player) in self.chip_list.borrow().iter().zip(players) {
            let duplicate = players.iter().any(|p| p.bus_name != player.bus_name && p.name() == player.name());
            let text = if duplicate && !player.title.is_empty() { &player.title } else { player.name() };
            chip.label.set_label(text);
            chip.button.set_tooltip_text(Some(&format!("{}\n{}", player.name(), player.title)));
            if active.is_some_and(|p| p.bus_name == chip.bus_name) {
                chip.button.add_css_class("active");
            } else {
                chip.button.remove_css_class("active");
            }
        }
    }

    fn chip(self: &Rc<Self>, player: &Player) -> Chip {
        let label = gtk::Label::builder()
            .label(player.name())
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(16)
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .css_classes(["chip", "media-chip"])
            .build();
        let weak = Rc::downgrade(self);
        let bus_name = player.bus_name.clone();
        button.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.media.select(&bus_name);
            }
        });
        self.chips.append(&button);
        Chip {
            bus_name: player.bus_name.clone(),
            label,
            button,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_text() {
        assert_eq!(now_playing_text("Artist", "Song"), "Artist — Song");
        assert_eq!(now_playing_text("", "Song"), "Song");
    }

    #[test]
    fn times() {
        assert_eq!(fmt_time(0), "0:00");
        assert_eq!(fmt_time(-5), "0:00");
        assert_eq!(fmt_time(65_900_000), "1:05");
        assert_eq!(fmt_time(3_725_000_000), "1:02:05");
    }
}
