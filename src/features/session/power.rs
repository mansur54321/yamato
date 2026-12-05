//! The session menu, laid out as quickshell ii's session screen: "Session", the
//! hint, a 4×2 grid of big round buttons and the focused one's name under it; in
//! the ii style it dims the whole screen. Lock and the task manager run on the
//! first press; every other action needs a second press within 3 s. In test mode
//! nothing runs: the action is logged and shown in the OSD instead.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

use super::{cycle_focus, mirror_focus, swallow_repeats};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

/// How long an armed action waits for its second press.
const CONFIRM_WITHIN: Duration = Duration::from_secs(3);
/// A second press sooner than this after the previous one is ignored and restarts
/// the wait, so neither a double click nor a longer burst of clicks can confirm
/// before the label changed. Key auto-repeat is swallowed before it gets here.
const CONFIRM_AFTER: Duration = Duration::from_millis(300);
const CONFIRM_LABEL: &str = "Again";
/// ii's grid: four buttons per row.
const COLUMNS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Argv(&'static [&'static str]),
    /// A shell line spawned through niri, so what it starts is outside
    /// yamato.service and survives a restart of yamato.
    Sh(&'static str),
    /// niri's own quit, which ends the session.
    NiriQuit,
}

impl Command {
    fn describe(self) -> String {
        match self {
            Command::Argv(argv) => argv.join(" "),
            Command::Sh(line) => line.into(),
            Command::NiriQuit => "niri action quit --skip-confirmation".into(),
        }
    }
}

struct Choice {
    class: &'static str,
    /// Material Symbol, as ii draws the button.
    icon: &'static str,
    /// Kanji for the other styles.
    glyph: &'static str,
    /// ii's text, shown under the grid in the ii style.
    title: &'static str,
    label: &'static str,
    command: Command,
    confirm: bool,
}

/// In ii's order (SessionScreen.qml).
const CHOICES: [Choice; 8] = [
    Choice {
        class: "session-lock",
        icon: "lock",
        glyph: "鎖",
        title: "Lock",
        label: "Lock",
        // Only hypridle turns the Lock signal into yamato-lock; when it is down,
        // the locker is started directly.
        command: Command::Sh(
            "loginctl lock-session; sleep 1; pidof -q hyprlock || exec ~/.local/bin/yamato-lock",
        ),
        confirm: false,
    },
    Choice {
        class: "session-suspend",
        icon: "dark_mode",
        glyph: "眠",
        title: "Sleep",
        label: "Sleep",
        command: Command::Argv(&["systemctl", "suspend"]),
        confirm: true,
    },
    Choice {
        class: "session-logout",
        icon: "logout",
        glyph: "退",
        title: "Logout",
        label: "Log out",
        command: Command::NiriQuit,
        confirm: true,
    },
    Choice {
        class: "session-taskmanager",
        icon: "browse_activity",
        glyph: "管",
        title: "Task Manager",
        label: "Task manager",
        // ii's apps.taskManager (plasma-systemmonitor) is not installed here.
        command: Command::Sh("missioncenter"),
        confirm: false,
    },
    Choice {
        class: "session-hibernate",
        icon: "downloading",
        glyph: "冬",
        title: "Hibernate",
        label: "Hibernate",
        command: Command::Argv(&["systemctl", "hibernate"]),
        confirm: true,
    },
    Choice {
        class: "session-poweroff",
        icon: "power_settings_new",
        glyph: "終",
        title: "Shutdown",
        label: "Shut down",
        command: Command::Argv(&["systemctl", "poweroff"]),
        confirm: true,
    },
    Choice {
        class: "session-reboot",
        icon: "restart_alt",
        glyph: "再",
        title: "Reboot",
        label: "Reboot",
        command: Command::Argv(&["systemctl", "reboot"]),
        confirm: true,
    },
    Choice {
        class: "session-firmware",
        icon: "settings_applications",
        glyph: "基",
        title: "Reboot to firmware settings",
        label: "To UEFI",
        command: Command::Argv(&["systemctl", "reboot", "--firmware-setup"]),
        confirm: true,
    },
];

#[derive(Debug, PartialEq, Eq)]
enum Press {
    Run,
    Arm,
    Ignore,
}

/// What a press on choice `i` at `now` does, given the armed choice and when it was
/// last pressed. An ignored press counts as the last one from then on.
fn on_press(i: usize, armed: Option<(usize, &mut Instant)>, now: Instant) -> Press {
    match armed {
        _ if !CHOICES[i].confirm => Press::Run,
        Some((a, last)) if a == i && now.saturating_duration_since(*last) >= CONFIRM_AFTER => {
            Press::Run
        }
        Some((a, last)) if a == i => {
            *last = now;
            Press::Ignore
        }
        _ => Press::Arm,
    }
}

struct Armed {
    index: usize,
    /// The last press on it: the one that armed it, or a later ignored one.
    at: Instant,
    timeout: glib::SourceId,
}

struct Menu {
    shell: Shell,
    window: gtk::Window,
    content: gtk::Box,
    title: gtk::Label,
    hint: gtk::Label,
    description: gtk::Label,
    buttons: Vec<gtk::Button>,
    icons: Vec<gtk::Label>,
    glyphs: Vec<gtk::Label>,
    labels: Vec<gtk::Label>,
    armed: RefCell<Option<Armed>>,
    /// False from the start of the closing animation, while the buttons still take
    /// keys.
    open: Cell<bool>,
    /// ii's full-screen look, chosen when the menu opens.
    ii: Cell<bool>,
}

pub fn panel(shell: &Shell) -> Panel {
    let grid = gtk::Grid::builder()
        .column_spacing(15)
        .row_spacing(15)
        .column_homogeneous(true)
        .halign(gtk::Align::Center)
        .css_classes(["session-actions"])
        .build();
    let (mut buttons, mut icons, mut glyphs, mut labels) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, choice) in CHOICES.iter().enumerate() {
        let icon = util::icon(choice.icon);
        icon.add_css_class("session-icon");
        let glyph = gtk::Label::builder()
            .label(choice.glyph)
            .css_classes(["display", "session-glyph"])
            .build();
        let label =
            gtk::Label::builder().label(choice.label).css_classes(["session-label"]).build();
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .css_classes(["session-column"])
            .build();
        column.append(&icon);
        column.append(&glyph);
        column.append(&label);
        let button = gtk::Button::builder()
            .child(&column)
            .tooltip_text(choice.title)
            .css_classes(["session-action", choice.class])
            .build();
        grid.attach(&button, (i % COLUMNS) as i32, (i / COLUMNS) as i32, 1, 1);
        buttons.push(button);
        icons.push(icon);
        glyphs.push(glyph);
        labels.push(label);
    }
    let title = gtk::Label::builder().css_classes(["section-title"]).build();
    let hint = gtk::Label::builder()
        .label("Arrow keys to navigate, Enter to select\nEsc or click anywhere to cancel")
        .justify(gtk::Justification::Center)
        .css_classes(["session-hint"])
        .build();
    let description = gtk::Label::builder()
        .halign(gtk::Align::Center)
        .css_classes(["session-description"])
        .build();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .css_classes(["session-main"])
        .build();
    let heading = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    heading.append(&title);
    heading.append(&hint);
    column.append(&heading);
    column.append(&grid);
    column.append(&description);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section", "session-screen"])
        .build();
    content.append(&column);
    let panel = Panel::new(shell, "session", Placement::Center, Reveal::Fade, &content);
    mirror_focus(panel.window(), "session-action");
    swallow_repeats(panel.window());

    let menu = Rc::new(Menu {
        shell: shell.clone(),
        window: panel.window().clone(),
        content: content.clone(),
        title,
        hint,
        description,
        buttons,
        icons,
        glyphs,
        labels,
        armed: RefCell::new(None),
        open: Cell::new(false),
        ii: Cell::new(false),
    });
    for (i, button) in menu.buttons.iter().enumerate() {
        let weak = Rc::downgrade(&menu);
        button.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.press(i);
            }
        });
    }
    let weak = Rc::downgrade(&menu);
    panel.window().connect_focus_widget_notify(move |_| {
        if let Some(menu) = weak.upgrade() {
            menu.describe();
        }
    });

    let keys = gtk::EventControllerKey::new();
    let m = menu.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        use gdk::Key;
        if !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            // Single-key mnemonics (respecting the same two-press confirmation guard).
            let mnemonic = match key {
                Key::l | Key::L => Some(0), // Lock
                Key::s | Key::S => Some(1), // Sleep
                Key::e | Key::E => Some(2), // Logout
                Key::t | Key::T => Some(3), // Task Manager
                Key::h | Key::H => Some(4), // Hibernate
                Key::p | Key::P => Some(5), // Shutdown
                Key::r | Key::R => Some(6), // Reboot
                Key::u | Key::U => Some(7), // UEFI
                _ => None,
            };
            if let Some(idx) = mnemonic {
                m.buttons[idx].grab_focus();
                m.press(idx);
                return glib::Propagation::Stop;
            }
        }
        let focused = m.buttons.iter().position(|b| b.is_focus());
        match (key, focused) {
            (Key::Tab, _) => cycle_focus(&m.buttons, 1),
            (Key::ISO_Left_Tab, _) => cycle_focus(&m.buttons, -1),
            (Key::Left | Key::Right | Key::Up | Key::Down, None) => {
                m.buttons[0].grab_focus();
            }
            (Key::Left | Key::Right | Key::Up | Key::Down, Some(i)) => {
                if let Some(next) = neighbour(i, key) {
                    m.buttons[next].grab_focus();
                }
            }
            _ => return glib::Propagation::Proceed,
        };
        glib::Propagation::Stop
    });
    content.add_controller(keys);

    // ii: a click anywhere but on a button cancels.
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
    let weak = Rc::downgrade(&menu);
    click.connect_released(move |gesture, _, x, y| {
        let Some(menu) = weak.upgrade() else { return };
        let on_button = menu
            .content
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|w| w.is::<gtk::Button>() || w.ancestor(gtk::Button::static_type()).is_some());
        if menu.ii.get() && !on_button {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Err(e) = menu.shell.close_panel("session") {
                log::warn!("{e}");
            }
        }
    });
    content.add_controller(click);

    let m = menu.clone();
    panel.connect_opened(move || {
        m.open.set(true);
        m.disarm();
        m.set_look(m.shell.style().current() == "ii");
        m.buttons[0].grab_focus();
        m.describe();
    });
    panel.connect_closed(move || {
        menu.open.set(false);
        menu.disarm();
    });
    panel
}

/// ii's KeyNavigation in the 4×2 grid: no wrapping at the edges.
fn neighbour(i: usize, key: gdk::Key) -> Option<usize> {
    let (row, col) = (i / COLUMNS, i % COLUMNS);
    let rows = CHOICES.len().div_ceil(COLUMNS);
    match key {
        gdk::Key::Left if col > 0 => Some(i - 1),
        gdk::Key::Right if col + 1 < COLUMNS && i + 1 < CHOICES.len() => Some(i + 1),
        gdk::Key::Up if row > 0 => Some(i - COLUMNS),
        gdk::Key::Down if row + 1 < rows && i + COLUMNS < CHOICES.len() => Some(i + COLUMNS),
        _ => None,
    }
}

impl Menu {
    /// ii: full screen, icons, English titles and the name of the focused button
    /// under the grid. Elsewhere: a centred card of kanji with a label on each.
    fn set_look(&self, ii: bool) {
        self.ii.set(ii);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            self.window.set_anchor(edge, ii);
        }
        // Only a resizable window takes the size the compositor gives it; ii's
        // screen also dims the bar.
        self.window.set_resizable(ii);
        self.window.set_exclusive_zone(if ii { -1 } else { 0 });
        self.content.set_vexpand(ii);
        self.content.set_hexpand(ii);
        for i in 0..CHOICES.len() {
            self.icons[i].set_visible(ii);
            self.glyphs[i].set_visible(!ii);
            self.labels[i].set_visible(!ii);
        }
        self.title.set_label(if ii { "Session" } else { "終了 · SESSION" });
        self.title.set_xalign(if ii { 0.5 } else { 0.0 });
        self.title.set_css_classes(if ii { &["session-title"] } else { &["section-title"] });
        self.hint.set_visible(ii);
        self.description.set_visible(ii);
    }

    /// The focused button's title, or the confirmation it waits for.
    fn describe(&self) {
        let Some(i) = self.buttons.iter().position(|b| b.is_focus()) else { return };
        let armed = self.armed.borrow().as_ref().is_some_and(|a| a.index == i);
        let title = CHOICES[i].title;
        self.description.set_label(&if armed { format!("{title}: press again to confirm") } else { title.to_owned() });
        if armed {
            self.description.add_css_class("armed");
        } else {
            self.description.remove_css_class("armed");
        }
    }

    fn press(self: &Rc<Self>, i: usize) {
        if !self.open.get() {
            return;
        }
        let press = {
            let mut armed = self.armed.borrow_mut();
            on_press(i, armed.as_mut().map(|a| (a.index, &mut a.at)), Instant::now())
        };
        match press {
            Press::Ignore => {}
            Press::Arm => {
                self.disarm();
                self.arm(i);
            }
            Press::Run => {
                self.disarm();
                self.run(&CHOICES[i]);
            }
        }
    }

    fn arm(self: &Rc<Self>, i: usize) {
        self.buttons[i].add_css_class("armed");
        self.labels[i].set_label(CONFIRM_LABEL);
        let weak = Rc::downgrade(self);
        let timeout = glib::timeout_add_local_once(CONFIRM_WITHIN, move || {
            let Some(menu) = weak.upgrade() else { return };
            // The source is gone once it fired; only forget its id.
            let armed = menu.armed.borrow_mut().take();
            if let Some(armed) = armed {
                menu.reset(armed.index);
            }
        });
        *self.armed.borrow_mut() = Some(Armed { index: i, at: Instant::now(), timeout });
        self.describe();
    }

    fn disarm(&self) {
        let armed = self.armed.borrow_mut().take();
        if let Some(armed) = armed {
            armed.timeout.remove();
            self.reset(armed.index);
        }
    }

    fn reset(&self, i: usize) {
        self.buttons[i].remove_css_class("armed");
        self.labels[i].set_label(CHOICES[i].label);
        self.describe();
    }

    fn run(&self, choice: &Choice) {
        if let Err(e) = self.shell.close_panel("session") {
            log::warn!("{e}");
        }
        if util::is_test() {
            log::info!("session: test mode, not running `{}`", choice.command.describe());
            self.shell.osd().show(choice.glyph, choice.label, None);
            return;
        }
        log::info!("session: {}", choice.command.describe());
        match choice.command {
            Command::Argv(argv) => util::spawn_argv(argv),
            Command::Sh("missioncenter") if glib::find_program_in_path("missioncenter").is_none() => {
                let _ = self.shell.open_panel("system");
            }
            Command::Sh(line) => self.shell.spawn(line),
            Command::NiriQuit => {
                self.shell.niri().action(niri_ipc::Action::Quit { skip_confirmation: true })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lock_and_the_task_manager_run_on_the_first_press() {
        let unconfirmed: Vec<_> = CHOICES.iter().filter(|c| !c.confirm).map(|c| c.class).collect();
        assert_eq!(unconfirmed, ["session-lock", "session-taskmanager"]);
        let now = Instant::now();
        assert_eq!(on_press(0, None, now), Press::Run);
        assert_eq!(on_press(3, None, now), Press::Run);
        for i in [1, 2, 4, 5, 6, 7] {
            assert_eq!(on_press(i, None, now), Press::Arm, "{}", CHOICES[i].class);
        }
    }

    #[test]
    fn second_press_confirms_only_the_armed_action() {
        let armed = Instant::now();
        // Shutdown (5) armed at `armed`, pressed again at `now`.
        let press = |i, now| {
            let mut last = armed;
            on_press(i, Some((5, &mut last)), now)
        };
        let later = armed + CONFIRM_AFTER + Duration::from_millis(1);
        assert_eq!(press(5, later), Press::Run);
        assert_eq!(press(5, armed + Duration::from_millis(20)), Press::Ignore);
        assert_eq!(press(6, later), Press::Arm);
        assert_eq!(press(0, later), Press::Run);
    }

    #[test]
    fn a_burst_of_clicks_cannot_confirm() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(on_press(5, None, at(0)), Press::Arm);
        let mut last = at(0);
        assert_eq!(on_press(5, Some((5, &mut last)), at(150)), Press::Ignore);
        // 300 ms after arming, but only 150 ms after the previous click.
        assert_eq!(on_press(5, Some((5, &mut last)), at(300)), Press::Ignore);
        assert_eq!(on_press(5, Some((5, &mut last)), at(600)), Press::Run);
    }

    #[test]
    fn commands() {
        let described: Vec<_> = CHOICES.iter().map(|c| c.command.describe()).collect();
        assert_eq!(
            described,
            [
                "loginctl lock-session; sleep 1; pidof -q hyprlock || exec ~/.local/bin/yamato-lock",
                "systemctl suspend",
                "niri action quit --skip-confirmation",
                "missioncenter",
                "systemctl hibernate",
                "systemctl poweroff",
                "systemctl reboot",
                "systemctl reboot --firmware-setup",
            ]
        );
    }

    #[test]
    fn arrows_move_through_the_grid_without_wrapping() {
        use gdk::Key;
        assert_eq!(neighbour(0, Key::Right), Some(1));
        assert_eq!(neighbour(0, Key::Left), None);
        assert_eq!(neighbour(0, Key::Down), Some(4));
        assert_eq!(neighbour(3, Key::Right), None);
        assert_eq!(neighbour(7, Key::Up), Some(3));
        assert_eq!(neighbour(5, Key::Down), None);
    }
}
