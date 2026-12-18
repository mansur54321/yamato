//! The shell object: application lifetime, the registries features plug into
//! (services, IPC commands, panels) and one bar per monitor.

use std::any::{Any, TypeId};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

use crate::niri::Niri;
use crate::osd::Osd;
use crate::panel::Panel;
use crate::style::StyleManager;
use crate::util::Subscribers;
use crate::{bar, features, ipc, util};

pub const APP_ID: &str = "dev.yamato.Shell";

type CommandFn = dyn Fn(&Shell, &[String]) -> Result<String, String>;
type PanelBuilder = dyn Fn(&Shell) -> Panel;

struct Command {
    help: &'static str,
    run: Rc<CommandFn>,
}

pub struct ShellInner {
    app: gtk::Application,
    _hold: gio::ApplicationHoldGuard,
    display: gdk::Display,
    niri: Niri,
    style: StyleManager,
    services: RefCell<HashMap<TypeId, Rc<dyn Any>>>,
    commands: RefCell<BTreeMap<String, Command>>,
    panel_builders: RefCell<BTreeMap<String, Rc<PanelBuilder>>>,
    /// Bar modules by the panel they open, one per bar.
    panel_anchors: RefCell<HashMap<String, Vec<glib::WeakRef<gtk::Widget>>>>,
    panels: RefCell<HashMap<String, Panel>>,
    dnd: Cell<bool>,
    dnd_changed: Subscribers<bool>,
    locked: Cell<bool>,
    locked_changed: Subscribers<bool>,
    bars: RefCell<Vec<bar::Bar>>,
    osd: OnceCell<Osd>,
    /// Windows hidden for live-wallpaper lockscreen (`yamato-msg lock on`), restored on `lock off`.
    lock_hidden: RefCell<Vec<glib::WeakRef<gtk::Window>>>,
    lock_bars_shown: Cell<Option<bool>>,
}

/// Cheap handle to the shell; clone it into callbacks freely (it lives for the whole
/// process, so reference cycles through widgets are harmless).
#[derive(Clone)]
pub struct Shell(Rc<ShellInner>);

thread_local! {
    static SHELL: OnceCell<Shell> = const { OnceCell::new() };
}

/// True when every DRM GPU in `/sys/class/drm` is NVIDIA (`0x10de`).
/// On pure NVIDIA desktops (never hybrid iGPU+dGPU laptops), skipping Mesa's EGL
/// ICD avoids mapping `libEGL_mesa` + `libgallium` + `libLLVM` (~30–40 MB RSS).
fn nvidia_only_gpu() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else { return false };
    let mut found = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("card") || !name[4..].bytes().all(|b| b.is_ascii_digit()) || name.len() <= 4 {
            continue;
        }
        let Ok(vendor) = std::fs::read_to_string(entry.path().join("device/vendor")) else { continue };
        found = true;
        if vendor.trim() != "0x10de" {
            return false;
        }
    }
    found
}

/// Sets what GTK reads from the environment, where the user has not; `more` on
/// top of what every yamato process wants.
fn prepare(more: &[(&str, &str)]) {
    util::tune_allocator();
    let wanted = [
        // The accessibility bus costs memory and wakeups and nothing here needs it.
        ("GTK_A11Y", "none"),
        // GTK's settings round trip to xdg-desktop-portal costs ~250 ms of start-up,
        // and at login it waits for the portal to come up; `desktop_settings` reads
        // the same keys from dconf instead.
        ("GDK_DEBUG", "no-portals"),
        // Keep game Vulkan post-processing/frame-gen layers out of GTK's renderer.
        ("DISABLE_LSFGVK", "1"),
        ("MANGOHUD", "0"),
        ("ENABLE_VKBASALT", "0"),
    ];
    for (k, v) in wanted.iter().chain(more) {
        if std::env::var_os(k).is_none() {
            // SAFETY: still single-threaded, before GTK, Vulkan or any thread starts.
            unsafe { std::env::set_var(k, v) };
        }
    }
    // When running on GL/Cairo, disable GDK's eager Vulkan probe so it does not
    // spin up Vulkan shader/analysis threads or allocate unused Vulkan device memory.
    if std::env::var_os("GDK_DISABLE").is_none()
        && std::env::var("GSK_RENDERER").is_ok_and(|r| matches!(r.as_str(), "gl" | "ngl" | "cairo"))
    {
        // SAFETY: still single-threaded, before GTK initializes.
        unsafe { std::env::set_var("GDK_DISABLE", "vulkan") };
    }
    // On pure NVIDIA desktops, point GLVND directly at NVIDIA's EGL vendor file so
    // EGL enumeration does not dlopen Mesa/Gallium/LLVM (~30–40 MB RSS).
    const NV_EGL: &str = "/usr/share/glvnd/egl_vendor.d/10_nvidia.json";
    if std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none()
        && std::path::Path::new(NV_EGL).is_file()
        && nvidia_only_gpu()
    {
        // SAFETY: still single-threaded, before EGL/GTK initializes.
        unsafe { std::env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", NV_EGL) };
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("yamato=info"))
        .init();
}

/// `yamato scene-host <style>`: the style's scene (features/scene) in a process
/// of its own, started and kept by the shell.
pub fn run_scene(style: &str) -> ExitCode {
    // On a full card the Vulkan driver refuses memory and GTK's Vulkan
    // renderer dies of it; the GL driver makes room instead.
    let mut env = vec![("GSK_RENDERER", "gl")];
    // The clips are decoded by the card, a third of a CPU core less. NVIDIA's
    // decoders cannot open while a game fills the card's memory: the scene then
    // leaves and the shell starts it again on the CPU (features::scene).
    if features::scene::software_decoding() {
        env.push((
            "GST_PLUGIN_FEATURE_RANK",
            "nvh264dec:NONE,nvh264sldec:NONE,nvh265dec:NONE,nvh265sldec:NONE,nvvp9dec:NONE,nvav1dec:NONE",
        ));
    }
    prepare(&env);
    let app = gtk::Application::builder()
        .application_id(format!("{APP_ID}.scene"))
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let (style, state) = (style.to_owned(), Rc::new(Cell::new(None)));
    let s = state.clone();
    app.connect_activate(move |app| {
        if s.get().is_some() {
            return;
        }
        desktop_settings();
        let started = features::scene::host(app, &style);
        s.set(Some(started.is_ok()));
        if let Err(e) = started {
            log::error!("scene: {e}");
            app.quit();
        }
    });
    let code = app.run_with_args::<&str>(&[]);
    if state.get() != Some(true) {
        return ExitCode::FAILURE;
    }
    code.into()
}

pub fn run() -> ExitCode {
    prepare(&[]);

    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        if SHELL.with(|s| s.get().is_some()) {
            return;
        }
        match Shell::start(app) {
            Ok(shell) => SHELL.with(|s| {
                let _ = s.set(shell);
            }),
            Err(e) => {
                log::error!("{e}");
                app.quit();
            }
        }
    });
    let code = app.run_with_args::<&str>(&[]);
    if SHELL.with(|s| s.get().is_none()) {
        return ExitCode::FAILURE;
    }
    code.into()
}

/// What the portal would have handed GTK: icon theme, fonts and cursor from
/// org.gnome.desktop.interface, kept live.
fn desktop_settings() {
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let found = gio::SettingsSchemaSource::default().and_then(|s| s.lookup(SCHEMA, true));
    let (Some(_), Some(gtk)) = (found, gtk::Settings::default()) else { return };
    let iface = gio::Settings::new(SCHEMA);
    // GTK's automatic rendering leaves fonts unhinted at scale 1: the top strokes
    // of T, I and 1 fall between pixel rows and fade, so text reads cut off at
    // the top. Manual rendering applies the hinting below.
    gtk.set_gtk_font_rendering(gtk::FontRendering::Manual);
    gtk.set_gtk_hint_font_metrics(true);
    let apply = move |iface: &gio::Settings| {
        gtk.set_gtk_icon_theme_name(Some(&iface.string("icon-theme")));
        gtk.set_gtk_font_name(Some(&iface.string("font-name")));
        gtk.set_gtk_cursor_theme_name(Some(&iface.string("cursor-theme")));
        gtk.set_gtk_cursor_theme_size(iface.int("cursor-size"));
        gtk.set_gtk_xft_hinting(i32::from(iface.string("font-hinting") != "none"));
        gtk.set_gtk_xft_hintstyle(Some(&format!("hint{}", iface.string("font-hinting"))));
        gtk.set_gtk_xft_antialias(i32::from(iface.string("font-antialiasing") != "none"));
    };
    apply(&iface);
    iface.connect_changed(None, move |iface, _| apply(iface));
    // The handler lives as long as the Settings object; the shell lives as long as
    // the process.
    std::mem::forget(iface);
}

impl Shell {
    fn start(app: &gtk::Application) -> Result<Shell, String> {
        let display = gdk::Display::default().ok_or("no display")?;
        desktop_settings();
        let saved_dnd = !util::is_test()
            && std::fs::read_to_string(util::state_dir().join("dnd"))
                .is_ok_and(|s| s.trim() == "1");
        let shell = Shell(Rc::new(ShellInner {
            app: app.clone(),
            _hold: app.hold(),
            style: StyleManager::new(&display),
            display,
            niri: Niri::new(),
            services: Default::default(),
            commands: Default::default(),
            panel_builders: Default::default(),
            panel_anchors: Default::default(),
            panels: Default::default(),
            dnd: Cell::new(saved_dnd),
            dnd_changed: Default::default(),
            locked: Cell::new(false),
            locked_changed: Default::default(),
            bars: Default::default(),
            osd: OnceCell::new(),
            lock_hidden: Default::default(),
            lock_bars_shown: Cell::new(None),
        }));
        ipc::serve(&shell)?;
        shell.register_builtin_commands();
        shell.style().apply_startup();
        features::init(&shell);
        shell.rebuild_bars();
        let meta = shell.style().meta();
        let previous = Cell::new((meta.layout(), meta.show_desktop()));
        let weak = Rc::downgrade(&shell.0);
        shell.style().connect_changed(move |_| {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            let shell = Shell(inner);
            let meta = shell.style().meta();
            let layout = meta.layout();
            let (old, had_desk) = previous.replace((layout, meta.show_desktop()));
            if (old == crate::style::Layout::Ii) != (layout == crate::style::Layout::Ii) {
                // ii has a grouped history and its own media layout.
                for name in ["media", "notifications"] {
                    let stale = shell.0.panels.borrow_mut().remove(name);
                    if let Some(panel) = stale {
                        panel.close();
                        panel.window().destroy();
                    }
                }
            }
            if old != layout || had_desk != meta.show_desktop() {
                shell.rebuild_bars();
            }
            glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(&shell.0);
        shell.0.display.monitors().connect_items_changed(move |_, _, _, _| {
            if let Some(inner) = weak.upgrade() {
                Shell(inner).rebuild_bars();
            }
        });
        log::info!("yamato {} started", env!("CARGO_PKG_VERSION"));
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), util::trim_heap);
        glib::timeout_add_seconds_local(300, || {
            util::trim_heap();
            glib::ControlFlow::Continue
        });
        Ok(shell)
    }

    pub fn app(&self) -> &gtk::Application {
        &self.0.app
    }

    pub fn display(&self) -> &gdk::Display {
        &self.0.display
    }

    pub fn niri(&self) -> &Niri {
        &self.0.niri
    }

    pub fn style(&self) -> &StyleManager {
        &self.0.style
    }

    pub fn osd(&self) -> &Osd {
        self.0.osd.get_or_init(|| Osd::new(self))
    }

    pub fn quit(&self) {
        self.0.app.quit();
    }

    // ---- services -------------------------------------------------------------

    /// Shares an object between features, keyed by its type.
    pub fn provide<T: 'static>(&self, service: Rc<T>) {
        self.0.services.borrow_mut().insert(TypeId::of::<T>(), service);
    }

    pub fn get<T: 'static>(&self) -> Option<Rc<T>> {
        let service = self.0.services.borrow().get(&TypeId::of::<T>()).cloned()?;
        service.downcast::<T>().ok()
    }

    // ---- IPC commands -----------------------------------------------------------

    /// Adds a `yamato msg <name> …` command. `help` is one line: arguments and effect.
    pub fn register_command(
        &self,
        name: &str,
        help: &'static str,
        run: impl Fn(&Shell, &[String]) -> Result<String, String> + 'static,
    ) {
        let command = Command { help, run: Rc::new(run) };
        if self.0.commands.borrow_mut().insert(name.to_owned(), command).is_some() {
            log::warn!("command `{name}` registered twice");
        }
    }

    pub fn run_command(&self, args: &[String]) -> Result<String, String> {
        let (name, rest) = args.split_first().ok_or("empty command, try `help`")?;
        let run = self
            .0
            .commands
            .borrow()
            .get(name.as_str())
            .map(|c| c.run.clone())
            .ok_or_else(|| format!("unknown command `{name}`, try `help`"))?;
        run(self, rest)
    }

    // ---- panels -------------------------------------------------------------------

    /// An SNI item may live on the bar or inside a keyboard-interactive panel.
    /// Resolve the host at popup time, after the lazy builder has returned.
    pub(crate) fn panel_for_window(window: &gtk::Window) -> Option<Panel> {
        SHELL.with(|slot| {
            let shell = slot.get()?;
            shell.0.panels.borrow().values().find(|p| p.window() == window).cloned()
        })
    }

    /// Registers a panel; `build` runs on first open, the panel is kept afterwards.
    pub fn register_panel(&self, name: &str, build: impl Fn(&Shell) -> Panel + 'static) {
        self.0.panel_builders.borrow_mut().insert(name.to_owned(), Rc::new(build));
    }

    pub fn panel(&self, name: &str) -> Result<Panel, String> {
        if let Some(panel) = self.0.panels.borrow().get(name) {
            return Ok(panel.clone());
        }
        let build = self.0.panel_builders.borrow().get(name).cloned();
        let build = build.ok_or_else(|| format!("unknown panel `{name}`"))?;
        let panel = build(self);
        // The tooltip of the module that opened it would stay between the bar and
        // the panel.
        for (open, shell, name) in [(true, self.clone(), name.to_owned()), (false, self.clone(), name.to_owned())] {
            let tooltips = move || {
                // The overview changes its source button when switching modes.
                if name != "overview" { shell.mark_anchor(&name, open); }
            };
            if open { panel.connect_opened(tooltips) } else { panel.connect_closed(tooltips) }
        }
        self.0.panels.borrow_mut().insert(name.to_owned(), panel.clone());
        Ok(panel)
    }

    pub(crate) fn mark_anchor(&self, name: &str, open: bool) {
        let anchors = self.0.panel_anchors.borrow();
        for module in anchors.get(name).into_iter().flatten().filter_map(|w| w.upgrade()) {
            if open { module.add_css_class("panel-open") } else { module.remove_css_class("panel-open") }
            module.set_has_tooltip(!open && module.tooltip_text().is_some());
        }
    }

    /// Opens a panel on the focused output; only one panel is open at a time.
    pub fn open_panel(&self, name: &str) -> Result<(), String> {
        if self.locked() {
            return Ok(());
        }
        let panel = self.panel(name)?;
        features::tray::close_menu();
        let others: Vec<Panel> = self
            .0
            .panels
            .borrow()
            .iter()
            .filter(|(n, p)| n.as_str() != name && p.window().is_visible())
            .map(|(_, p)| p.clone())
            .collect();
        // Still closing counts too: a button in a panel may close it first.
        for other in others {
            other.close();
            // The compositor can transfer focus on unmap even if we skip
            // the outgoing animation. Arm the handoff before hiding it.
            panel.hold_while_closing(&other);
            if crate::anim::motion().glass { other.finish_exit(); }
        }
        let monitor = self.focused_monitor();
        let rail = self.style().meta().rail;
        let centered = name == "overview" && features::overview::workspace_request(self);
        let at = if centered { None } else { self.anchor_position(name, monitor.as_ref(), rail) };
        panel.set_under(at, rail);
        panel.open(monitor.as_ref());
        Ok(())
    }

    /// The bar module `name`'s panel belongs to: the panel opens under it, however
    /// it was asked for (a click, a bind, a command).
    pub fn anchor_panel(&self, name: &str, module: &impl IsA<gtk::Widget>) {
        let mut anchors = self.0.panel_anchors.borrow_mut();
        let list = anchors.entry(name.to_owned()).or_default();
        list.retain(|w| w.upgrade().is_some());
        list.push(module.upcast_ref::<gtk::Widget>().downgrade());
    }

    /// Controls use this to supply actions missing from the current bar.
    pub(crate) fn on_bar(&self, name: &str) -> bool {
        self.anchor_position(name, self.focused_monitor().as_ref(), self.style().meta().rail).is_some()
    }

    /// Centre of the module along the long axis of this output's bar.
    fn anchor_position(&self, name: &str, monitor: Option<&gdk::Monitor>, rail: bool) -> Option<f64> {
        let anchors = self.0.panel_anchors.borrow();
        let modules: Vec<gtk::Widget> =
            anchors.get(name)?.iter().filter_map(|w| w.upgrade()).filter(|w| w.is_mapped()).collect();
        let on = |w: &gtk::Widget| w.native().and_then(|n| n.surface()).and_then(|s| w.display().monitor_at_surface(&s));
        let module = match monitor {
            Some(monitor) => modules.iter().find(|w| on(w).as_ref() == Some(monitor))?,
            None => modules.first()?,
        };
        let bounds = module.compute_bounds(&module.root()?)?;
        Some(f64::from(if rail {
            bounds.y() + bounds.height() / 2.0
        } else {
            bounds.x() + bounds.width() / 2.0
        }))
    }

    pub fn close_panel(&self, name: &str) -> Result<(), String> {
        if !self.0.panel_builders.borrow().contains_key(name) {
            return Err(format!("unknown panel `{name}`"));
        }
        if let Some(panel) = self.0.panels.borrow().get(name).cloned() {
            panel.close();
        }
        Ok(())
    }

    pub fn is_panel_open(&self, name: &str) -> bool {
        self.0.panels.borrow().get(name).is_some_and(Panel::is_open)
    }

    pub fn toggle_panel(&self, name: &str) -> Result<(), String> {
        if self.is_panel_open(name) { self.close_panel(name) } else { self.open_panel(name) }
    }

    pub fn close_all_panels(&self) {
        let open: Vec<Panel> = self.0.panels.borrow().values().filter(|p| p.is_open()).cloned().collect();
        for panel in open {
            panel.close();
        }
    }

    /// `toggle|open|close <name>` for a panel-like feature that is a command of its
    /// own (the overlay): `<name> <verb>`. `None` when `name` is a real panel.
    fn panel_verb(&self, name: &str, verb: &str) -> Option<Result<String, String>> {
        let alias = match name {
            "quick" => Some("instruments"),
            "system" if self.style().meta().layout() == crate::style::Layout::Ii => Some("sidebar_left"),
            features::sidebar_right::NAME => Some(features::sidebar_right::shortcut(self)),
            _ => None,
        };
        if let Some(target) = alias {
            return Some(match verb {
                "open" => self.open_panel(target),
                "close" => self.close_panel(target),
                _ => self.toggle_panel(target),
            }.map(|()| String::new()));
        }
        if self.0.panel_builders.borrow().contains_key(name) || !self.0.commands.borrow().contains_key(name) {
            return None;
        }
        Some(self.run_command(&[name.to_owned(), verb.to_owned()]))
    }

    pub fn panel_names(&self) -> Vec<String> {
        self.0.panel_builders.borrow().keys().cloned().collect()
    }

    // ---- do-not-disturb -------------------------------------------------------------

    pub fn dnd(&self) -> bool {
        self.0.dnd.get()
    }

    pub fn set_dnd(&self, on: bool) {
        if self.0.dnd.replace(on) != on {
            if !util::is_test() {
                let _ = util::write_atomic(&util::state_dir().join("dnd"), if on { b"1" } else { b"0" });
            }
            self.0.dnd_changed.emit(&on);
        }
    }

    pub fn connect_dnd(&self, f: impl Fn(&bool) -> glib::ControlFlow + 'static) {
        self.0.dnd_changed.add(f);
    }

    /// True while the session is locked via `yamato-msg lock on`.
    /// Suppresses notification popups, agenda flashes and panel opens over/behind the lockscreen.
    pub fn locked(&self) -> bool {
        self.0.locked.get()
    }

    pub fn connect_locked(&self, f: impl Fn(&bool) -> glib::ControlFlow + 'static) {
        self.0.locked_changed.add(f);
    }

    // ---- helpers ------------------------------------------------------------------

    /// Sends a desktop notification through the session bus (whoever serves it).
    pub fn notify(&self, summary: &str, body: &str) {
        self.send_notification(summary, body, HashMap::new());
    }

    /// Like `notify`, with critical urgency: it stays until dismissed and passes DND.
    pub fn notify_critical(&self, summary: &str, body: &str) {
        self.send_notification(summary, body, HashMap::from([("urgency".to_owned(), 2u8.to_variant())]));
    }

    fn send_notification(&self, summary: &str, body: &str, hints: HashMap<String, glib::Variant>) {
        let args = (
            "yamato",
            0u32,
            "",
            summary,
            body,
            Vec::<String>::new(),
            hints,
            -1i32,
        )
            .to_variant();
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            let Ok(bus) = bus else { return };
            bus.call(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "Notify",
                Some(&args),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                |r| {
                    if let Err(e) = r {
                        log::warn!("notify: {e}");
                    }
                },
            );
        });
    }

    /// Launches an app. Through niri when it is there, so the app gets niri's
    /// environment and its own scope, and outlives a restart of yamato.service.
    pub fn spawn(&self, cmdline: &str) {
        if self.0.niri.available() {
            self.0.niri.action(niri_ipc::Action::SpawnSh { command: cmdline.to_owned() });
        } else {
            util::spawn(cmdline);
        }
    }

    pub fn monitors(&self) -> Vec<gdk::Monitor> {
        self.0
            .display
            .monitors()
            .iter::<gdk::Monitor>()
            .filter_map(Result::ok)
            .collect()
    }

    /// The monitor of niri's focused output (falls back to the first monitor).
    pub fn focused_monitor(&self) -> Option<gdk::Monitor> {
        let monitors = self.monitors();
        let output = self.0.niri.focused_output();
        output
            .and_then(|name| {
                monitors
                    .iter()
                    .find(|m| m.connector().is_some_and(|c| c == name))
                    .cloned()
            })
            .or_else(|| monitors.into_iter().next())
    }

    pub fn bars(&self) -> Vec<bar::Bar> {
        self.0.bars.borrow().clone()
    }

    pub fn rebuild_bars(&self) {
        let shown = self.0.bars.borrow().first().is_none_or(bar::Bar::is_shown);
        for old in self.0.bars.take() {
            old.destroy();
        }
        self.0.panel_anchors.borrow_mut().clear();
        let bars = self.monitors().iter().map(|m| bar::Bar::new(self, m, shown)).collect();
        *self.0.bars.borrow_mut() = bars;
    }

    /// Hides non-wallpaper shell windows (bar, desktop clock, popups, panels)
    /// while a transparent lockscreen displays the live wallpaper behind it.
    fn set_lock_chrome_hidden(&self, hide: bool) {
        if self.0.locked.replace(hide) != hide {
            self.0.locked_changed.emit(&hide);
        }
        if hide {
            self.close_all_panels();
            if self.0.lock_bars_shown.get().is_none() {
                let bars = self.bars();
                let was_shown = bars.first().is_none_or(bar::Bar::is_shown);
                self.0.lock_bars_shown.set(Some(was_shown));
                for bar in bars {
                    bar.set_shown(false);
                }
            }
            let mut hidden = self.0.lock_hidden.borrow_mut();
            for win in self.0.app.windows() {
                if !win.is_visible() {
                    continue;
                }
                let ns = gtk4_layer_shell::LayerShell::namespace(&win);
                let is_chrome = matches!(
                    ns.as_deref(),
                    Some("yamato-desktop" | "yamato-overlay")
                ) || win.has_css_class("yamato-desktop");
                if is_chrome {
                    win.set_visible(false);
                    if !hidden.iter().any(|w| w.upgrade().as_ref() == Some(&win)) {
                        hidden.push(win.downgrade());
                    }
                }
            }
        } else {
            if let Some(was_shown) = self.0.lock_bars_shown.take() {
                for bar in self.bars() {
                    bar.set_shown(was_shown);
                }
            }
            for w in self.0.lock_hidden.borrow_mut().drain(..) {
                if let Some(win) = w.upgrade() {
                    win.set_visible(true);
                }
            }
        }
    }

    fn register_builtin_commands(&self) {
        self.register_command("ping", "check that the shell is alive", |_, _| Ok("pong".into()));
        self.register_command("help", "list commands", |shell, _| {
            let commands = shell.0.commands.borrow();
            let width = commands.keys().map(String::len).max().unwrap_or(0);
            Ok(commands
                .iter()
                .map(|(name, c)| format!("{name:width$}  {}", c.help))
                .collect::<Vec<_>>()
                .join("\n"))
        });
        self.register_command("toggle", "<panel>  open or close a panel", |shell, args| {
            let name = one_arg(args)?;
            shell.panel_verb(name, "toggle").unwrap_or_else(|| shell.toggle_panel(name).map(|_| String::new()))
        });
        self.register_command("open", "<panel>  open a panel", |shell, args| {
            let name = one_arg(args)?;
            shell.panel_verb(name, "open").unwrap_or_else(|| shell.open_panel(name).map(|_| String::new()))
        });
        self.register_command("close", "[panel]  close a panel (all when omitted)", |shell, args| {
            match args.first() {
                Some(name) => shell
                    .panel_verb(name, "close")
                    .unwrap_or_else(|| shell.close_panel(name).map(|_| String::new())),
                None => {
                    shell.close_all_panels();
                    Ok(String::new())
                }
            }
        });
        self.register_command("panels", "list panels", |shell, _| Ok(shell.panel_names().join("\n")));
        self.register_command("bar", "[toggle|show|hide]  bar visibility", |shell, args| {
            let bars = shell.bars();
            let shown = bars.first().is_some_and(bar::Bar::is_shown);
            let show = match args.first().map(String::as_str) {
                None | Some("toggle") => !shown,
                Some("show") => true,
                Some("hide") => false,
                Some(other) => return Err(format!("bad argument `{other}`")),
            };
            for bar in bars {
                bar.set_shown(show);
            }
            Ok(String::new())
        });
        self.register_command("lock", "<on|off>  hide shell chrome while keeping live wallpaper surfaces", |shell, args| {
            let on = match args.first().map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err("usage: lock <on|off>".into()),
            };
            shell.set_lock_chrome_hidden(on);
            Ok(String::new())
        });
        self.register_command("style", "[list|next|prev|<name>]  show or switch the style", |shell, args| {
            let style = shell.style();
            match args.first().map(String::as_str) {
                None => Ok(style.current()),
                Some("list") => Ok(style.list().join("\n")),
                Some("next") => style.cycle(1),
                Some("prev") => style.cycle(-1),
                Some(name) => style.apply(name).map(|_| name.to_owned()),
            }
        });
        self.register_command("reload", "re-read the current style from disk", |shell, _| {
            let name = shell.style().current();
            shell.style().apply(&name).map(|_| name)
        });
        self.register_command("osd", "<glyph> <text> [0..1]  show the on-screen display", |shell, args| {
            let [glyph, text, rest @ ..] = args else {
                return Err("usage: osd <glyph> <text> [value]".into());
            };
            let value = match rest.first() {
                Some(v) => Some(v.parse::<f64>().map_err(|e| format!("value: {e}"))?),
                None => None,
            };
            shell.osd().show(glyph, text, value);
            Ok(String::new())
        });
        self.register_command("dnd", "[on|off|toggle]  do-not-disturb", |shell, args| {
            match args.first().map(String::as_str) {
                None => {}
                Some("on") => shell.set_dnd(true),
                Some("off") => shell.set_dnd(false),
                Some("toggle") => shell.set_dnd(!shell.dnd()),
                Some(other) => return Err(format!("bad argument `{other}`")),
            }
            Ok(if shell.dnd() { "on" } else { "off" }.into())
        });
        self.register_command("quit", "exit the shell", |shell, _| {
            let shell = shell.clone();
            glib::idle_add_local_once(move || shell.quit());
            Ok(String::new())
        });
    }
}

fn one_arg(args: &[String]) -> Result<&str, String> {
    match args {
        [one] => Ok(one),
        _ => Err("expected exactly one argument".into()),
    }
}
