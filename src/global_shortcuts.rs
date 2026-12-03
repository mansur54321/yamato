//! Hyprland's hyprland_global_shortcuts_v1, for keys whose press and release both
//! matter, as quickshell's GlobalShortcut: `bind = …, global, yamato:<id>`. Other
//! compositors don't offer it, and `register` does nothing there.

use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::rc::Rc;

use gdk4_wayland::WaylandDisplay;
use gdk4_wayland::prelude::*;
use gtk::glib;
use wayland_client::backend::ObjectId;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};

#[allow(non_upper_case_globals, clippy::all)]
mod protocol {
    use wayland_client;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        wayland_scanner::generate_interfaces!("protocols/hyprland-global-shortcuts-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/hyprland-global-shortcuts-v1.xml");
}

use protocol::hyprland_global_shortcut_v1::{self, HyprlandGlobalShortcutV1};
use protocol::hyprland_global_shortcuts_manager_v1::HyprlandGlobalShortcutsManagerV1;

/// The app id in `global, yamato:<id>`.
const APP_ID: &str = "yamato";

#[derive(Default)]
struct State {
    /// (shortcut, pressed) in arrival order.
    events: Vec<(ObjectId, bool)>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<HyprlandGlobalShortcutsManagerV1, ()> for State {
    fn event(_: &mut Self, _: &HyprlandGlobalShortcutsManagerV1, _: <HyprlandGlobalShortcutsManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<HyprlandGlobalShortcutV1, ()> for State {
    fn event(state: &mut Self, shortcut: &HyprlandGlobalShortcutV1, event: hyprland_global_shortcut_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let pressed = matches!(event, hyprland_global_shortcut_v1::Event::Pressed { .. });
        state.events.push((shortcut.id(), pressed));
    }
}

type Handlers = Vec<(HyprlandGlobalShortcutV1, Rc<dyn Fn(bool)>)>;

/// The shell's own event queue on GTK's connection, read when the display fd is.
struct Shortcuts {
    conn: Connection,
    queue: RefCell<EventQueue<State>>,
    state: RefCell<State>,
    manager: HyprlandGlobalShortcutsManagerV1,
    handlers: RefCell<Handlers>,
}

thread_local! {
    static SHORTCUTS: Option<Rc<Shortcuts>> = init();
}

fn init() -> Option<Rc<Shortcuts>> {
    let display = gtk::gdk::Display::default()?.downcast::<WaylandDisplay>().ok()?;
    let conn = Connection::from_backend(display.wl_display()?.backend().upgrade()?);
    let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
    let manager = globals.bind::<HyprlandGlobalShortcutsManagerV1, _, _>(&queue.handle(), 1..=1, ()).ok()?;
    let shortcuts = Rc::new(Shortcuts {
        conn,
        queue: RefCell::new(queue),
        state: Default::default(),
        manager,
        handlers: Default::default(),
    });
    // As in focus_grab: GTK usually reads the socket first, the events are pending.
    let weak = Rc::downgrade(&shortcuts);
    let fd = shortcuts.conn.backend().poll_fd().as_raw_fd();
    glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
        let Some(shortcuts) = weak.upgrade() else { return glib::ControlFlow::Break };
        shortcuts.dispatch();
        glib::ControlFlow::Continue
    });
    Some(shortcuts)
}

impl Shortcuts {
    fn dispatch(&self) {
        if let Some(guard) = self.conn.prepare_read() {
            let _ = guard.read();
        }
        let mut queue = self.queue.borrow_mut();
        let _ = queue.dispatch_pending(&mut self.state.borrow_mut());
        drop(queue);
        let events = std::mem::take(&mut self.state.borrow_mut().events);
        for (id, pressed) in events {
            let handler = self.handlers.borrow().iter().find(|(s, _)| s.id() == id).map(|(_, f)| f.clone());
            if let Some(f) = handler {
                f(pressed);
            }
        }
    }
}

/// Registers `yamato:<id>`; `handler` gets true on press and false on release.
/// An id taken twice is a protocol error that kills the connection, so each id is
/// registered once per process.
pub fn register(id: &str, description: &str, handler: impl Fn(bool) + 'static) {
    let Some(shortcuts) = SHORTCUTS.with(|s| s.clone()) else { return };
    let handle = shortcuts.queue.borrow().handle();
    let shortcut = shortcuts.manager.register_shortcut(id.into(), APP_ID.into(), description.into(), String::new(), &handle, ());
    let _ = shortcuts.conn.flush();
    shortcuts.handlers.borrow_mut().push((shortcut, Rc::new(handler)));
}
