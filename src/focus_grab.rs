//! Hyprland's hyprland_focus_grab_v1, which ii's popups close by: a click outside the
//! grabbed surfaces clears the grab. Keyboard focus alone misses a click on an empty
//! workspace. Other compositors don't offer it, and `grab` returns `None` there.

use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::rc::Rc;

use gdk4_wayland::prelude::*;
use gdk4_wayland::{WaylandDisplay, WaylandSurface};
use gtk::{glib, prelude::*};
use wayland_client::backend::ObjectId;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};

#[allow(non_upper_case_globals, clippy::all)]
mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-focus-grab-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/hyprland-focus-grab-v1.xml");
}

use protocol::hyprland_focus_grab_manager_v1::HyprlandFocusGrabManagerV1;
use protocol::hyprland_focus_grab_v1::{self, HyprlandFocusGrabV1};

#[derive(Default)]
struct State {
    cleared: Vec<ObjectId>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<HyprlandFocusGrabManagerV1, ()> for State {
    fn event(_: &mut Self, _: &HyprlandFocusGrabManagerV1, _: <HyprlandFocusGrabManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<HyprlandFocusGrabV1, ()> for State {
    fn event(state: &mut Self, grab: &HyprlandFocusGrabV1, _: hyprland_focus_grab_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // `cleared` is its only event.
        state.cleared.push(grab.id());
    }
}

type Callbacks = Vec<(ObjectId, Rc<dyn Fn()>)>;

/// The shell's own event queue on GTK's connection, read when the display fd is.
struct Grabs {
    conn: Connection,
    queue: RefCell<EventQueue<State>>,
    state: RefCell<State>,
    manager: HyprlandFocusGrabManagerV1,
    callbacks: RefCell<Callbacks>,
}

thread_local! {
    static GRABS: Option<Rc<Grabs>> = init();
}

fn init() -> Option<Rc<Grabs>> {
    let display = gtk::gdk::Display::default()?.downcast::<WaylandDisplay>().ok()?;
    let conn = Connection::from_backend(display.wl_display()?.backend().upgrade()?);
    let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
    let manager = globals.bind::<HyprlandFocusGrabManagerV1, _, _>(&queue.handle(), 1..=1, ()).ok()?;
    let grabs = Rc::new(Grabs {
        conn,
        queue: RefCell::new(queue),
        state: Default::default(),
        manager,
        callbacks: Default::default(),
    });
    // GTK reads the socket in its source's check, before this watch dispatches, so
    // the read here is usually empty; the events for this queue are pending by then.
    let weak = Rc::downgrade(&grabs);
    let fd = grabs.conn.backend().poll_fd().as_raw_fd();
    glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
        let Some(grabs) = weak.upgrade() else { return glib::ControlFlow::Break };
        grabs.dispatch();
        glib::ControlFlow::Continue
    });
    Some(grabs)
}

impl Grabs {
    fn dispatch(&self) {
        if let Some(guard) = self.conn.prepare_read() {
            let _ = guard.read();
        }
        let mut queue = self.queue.borrow_mut();
        let _ = queue.dispatch_pending(&mut self.state.borrow_mut());
        drop(queue);
        let cleared = std::mem::take(&mut self.state.borrow_mut().cleared);
        for id in cleared {
            let callback = self.callbacks.borrow().iter().find(|(i, _)| *i == id).map(|(_, f)| f.clone());
            if let Some(f) = callback {
                f();
            }
        }
    }
}

/// An active grab; dropping it releases the focus.
pub struct Grab {
    grab: HyprlandFocusGrabV1,
    grabs: Rc<Grabs>,
}

/// Commit the keyboard target alone first. A bar and a closing sibling may
/// still be mapped, but neither should get the incoming panel's key events.
pub fn grab(panel: &gtk::Window, on_cleared: impl Fn() + 'static) -> Option<Grab> {
    let grabs = GRABS.with(|g| g.clone())?;
    let app = panel.application()?;
    let surface = panel.surface()?.downcast::<WaylandSurface>().ok()?.wl_surface()?;
    let handle = grabs.queue.borrow().handle();
    let grab = grabs.manager.create_grab(&handle, ());
    grab.add_surface(&surface);
    grab.commit();
    // A click on the bar can still switch panels. The desktop counts as outside.
    for window in app.windows().iter().filter(|w| {
        w.is_visible() && !w.has_css_class("yamato-panel")
            && !w.has_css_class("yamato-desktop") && !w.has_css_class("yamato-frequency")
    }) {
        let surface = window.surface().and_then(|s| s.downcast::<WaylandSurface>().ok());
        if let Some(surface) = surface.and_then(|s| s.wl_surface()) {
            grab.add_surface(&surface);
        }
    }
    grab.commit();
    let _ = grabs.conn.flush();
    grabs.callbacks.borrow_mut().push((grab.id(), Rc::new(on_cleared)));
    Some(Grab { grab, grabs })
}

impl Drop for Grab {
    fn drop(&mut self) {
        let id = self.grab.id();
        self.grabs.callbacks.borrow_mut().retain(|(i, _)| *i != id);
        self.grab.destroy();
        let _ = self.grabs.conn.flush();
    }
}
