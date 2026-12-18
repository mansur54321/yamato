//! niri state mirrored from its IPC event stream. A thread reads events, the main
//! loop applies them in batches and tells subscribers which parts changed.

use std::cell::{Cell, Ref, RefCell};
use std::io;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib};
use niri_ipc::socket::{SOCKET_PATH_ENV, Socket};
use niri_ipc::state::{EventStreamState, EventStreamStatePart};
use niri_ipc::{Action, Event, Request, Response, Window, Workspace};

use crate::util::Subscribers;

/// Which parts of the state an event batch touched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub workspaces: bool,
    /// Window list, titles, focus and urgency.
    pub windows: bool,
    /// Window geometry and focus timestamps (frequent; most widgets ignore it).
    pub layout: bool,
    pub keyboard: bool,
    pub overview: bool,
    pub config: bool,
    pub casts: bool,
}

impl Changed {
    pub const ALL: Changed = Changed {
        workspaces: true,
        windows: true,
        layout: true,
        keyboard: true,
        overview: true,
        config: true,
        casts: true,
    };

    fn of(event: &Event) -> Changed {
        let mut c = Changed::default();
        match event {
            Event::WorkspacesChanged { .. }
            | Event::WorkspaceUrgencyChanged { .. }
            | Event::WorkspaceActivated { .. }
            | Event::WorkspaceActiveWindowChanged { .. } => c.workspaces = true,
            Event::WindowsChanged { .. }
            | Event::WindowOpenedOrChanged { .. }
            | Event::WindowClosed { .. }
            | Event::WindowFocusChanged { .. }
            | Event::WindowUrgencyChanged { .. } => c.windows = true,
            Event::WindowLayoutsChanged { .. } | Event::WindowFocusTimestampChanged { .. } => {
                c.layout = true
            }
            Event::KeyboardLayoutsChanged { .. } | Event::KeyboardLayoutSwitched { .. } => {
                c.keyboard = true
            }
            Event::OverviewOpenedOrClosed { .. } => c.overview = true,
            Event::ConfigLoaded { .. } => c.config = true,
            Event::CastsChanged { .. } | Event::CastStartedOrChanged { .. } | Event::CastStopped { .. } => {
                c.casts = true
            }
            _ => {}
        }
        c
    }

    fn merge(&mut self, o: Changed) {
        self.workspaces |= o.workspaces;
        self.windows |= o.windows;
        self.layout |= o.layout;
        self.keyboard |= o.keyboard;
        self.overview |= o.overview;
        self.config |= o.config;
        self.casts |= o.casts;
    }

    fn any(&self) -> bool {
        *self != Changed::default()
    }
}

pub(crate) enum Msg {
    /// A new stream starts; niri replays the full state after this.
    Reset,
    ConfigReloaded,
    Event(Event),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    None,
    Niri,
    Hyprland,
}

struct Inner {
    available: bool,
    backend: Backend,
    state: RefCell<EventStreamState>,
    /// An event about something the state never saw was dropped on this stream.
    out_of_sync: Cell<bool>,
    changed: Subscribers<Changed>,
}

pub struct Niri(Rc<Inner>);

impl Niri {
    pub fn new() -> Self {
        let backend = if std::env::var_os(SOCKET_PATH_ENV).is_some_and(|s| !s.is_empty()) {
            Backend::Niri
        } else if crate::hypr::available() {
            Backend::Hyprland
        } else {
            Backend::None
        };
        let available = backend != Backend::None;
        let niri = Niri(Rc::new(Inner {
            available,
            backend,
            state: RefCell::new(EventStreamState::default()),
            out_of_sync: Cell::new(false),
            changed: Subscribers::default(),
        }));
        if !available {
            log::warn!("niri: neither {SOCKET_PATH_ENV} nor Hyprland found, workspace widgets stay empty");
            return niri;
        }
        let (tx, rx) = async_channel::unbounded();
        let spawned = std::thread::Builder::new()
            .name("yamato-wm".into())
            .spawn(move || match backend {
                Backend::Hyprland => crate::hypr::read_stream(tx),
                _ => read_stream(tx),
            });
        if let Err(e) = spawned {
            log::error!("niri: cannot start the event thread: {e}");
            return niri;
        }
        let weak = Rc::downgrade(&niri.0);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                let mut changed = inner.apply(msg);
                // Coalesce whatever already arrived into one notification.
                while let Ok(msg) = rx.try_recv() {
                    changed.merge(inner.apply(msg));
                }
                if changed.any() {
                    inner.changed.emit(&changed);
                }
            }
        });
        niri
    }

    pub fn available(&self) -> bool {
        self.0.available
    }

    pub fn backend(&self) -> Backend {
        self.0.backend
    }

    pub fn state(&self) -> Ref<'_, EventStreamState> {
        self.0.state.borrow()
    }

    /// Calls `f` now (with everything marked changed) and after every event batch.
    /// Return `ControlFlow::Break` to unsubscribe.
    pub fn subscribe(&self, f: impl Fn(&Changed) -> glib::ControlFlow + 'static) {
        if f(&Changed::ALL).is_continue() {
            self.0.changed.add(f);
        }
    }

    /// Runs a niri action without blocking the main loop.
    pub fn action(&self, action: Action) {
        if !self.0.available {
            return;
        }
        if self.0.backend == Backend::Hyprland {
            let handle = gio::spawn_blocking(move || crate::hypr::action(action));
            glib::spawn_future_local(async move {
                match handle.await {
                    Ok(Ok(())) => {}
                    Ok(Err(msg)) => log::warn!("hyprland action: {msg}"),
                    Err(_) => log::warn!("hyprland action: worker panicked"),
                }
            });
            return;
        }
        let handle = gio::spawn_blocking(move || {
            Socket::connect().and_then(|mut socket| socket.send(Request::Action(action)))
        });
        glib::spawn_future_local(async move {
            match handle.await {
                Ok(Ok(Ok(_))) => {}
                Ok(Ok(Err(msg))) => log::warn!("niri action: {msg}"),
                Ok(Err(e)) => log::warn!("niri action: {e}"),
                Err(_) => log::warn!("niri action: worker panicked"),
            }
        });
    }

    /// Name of the output that holds the focused workspace.
    pub fn focused_output(&self) -> Option<String> {
        let state = self.state();
        state.workspaces.workspaces.values().find(|w| w.is_focused)?.output.clone()
    }
}

impl Inner {
    fn apply(&self, msg: Msg) -> Changed {
        let mut state = self.state.borrow_mut();
        match msg {
            Msg::ConfigReloaded => Changed { config: true, ..Changed::default() },
            Msg::Reset => {
                *state = EventStreamState::default();
                self.out_of_sync.set(false);
                Changed::ALL
            }
            Msg::Event(mut event) => {
                if refers_to_unknown(&state, &event) {
                    if self.out_of_sync.replace(true) {
                        log::debug!("niri: event about something unknown: {event:?}");
                    } else {
                        log::warn!("niri: state out of sync (an event was skipped?): {event:?}");
                    }
                    // The windows it does know still moved.
                    let Event::WindowLayoutsChanged { changes } = &mut event else {
                        return Changed::default();
                    };
                    changes.retain(|(id, _)| state.windows.windows.contains_key(id));
                }
                let changed = Changed::of(&event);
                state.apply(event);
                changed
            }
        }
    }
}

/// Whether `event` is about a workspace, window or cast the state never saw, or
/// switches keyboard layouts it never got. niri-ipc's `apply` panics on those, which
/// aborts the shell. They follow a skipped event this niri-ipc cannot parse, such as
/// a cast of a kind added in a newer niri.
fn refers_to_unknown(state: &EventStreamState, event: &Event) -> bool {
    let (workspaces, windows) = (&state.workspaces.workspaces, &state.windows.windows);
    match event {
        Event::WorkspaceActivated { id, .. } => !workspaces.contains_key(id),
        Event::WorkspaceActiveWindowChanged { workspace_id, .. } => {
            !workspaces.contains_key(workspace_id)
        }
        Event::WindowClosed { id } => !windows.contains_key(id),
        Event::WindowLayoutsChanged { changes } => {
            changes.iter().any(|(id, _)| !windows.contains_key(id))
        }
        Event::KeyboardLayoutSwitched { .. } => state.keyboard_layouts.keyboard_layouts.is_none(),
        Event::CastStopped { stream_id } => !state.casts.casts.contains_key(stream_id),
        _ => false,
    }
}

/// Event thread: keeps a stream open, reconnecting after errors, until the main
/// loop drops the receiver.
fn read_stream(tx: async_channel::Sender<Msg>) {
    loop {
        match open_stream() {
            Ok(mut next) => {
                if tx.send_blocking(Msg::Reset).is_err() {
                    return;
                }
                loop {
                    match next() {
                        Ok(event) => {
                            if tx.send_blocking(Msg::Event(event)).is_err() {
                                return;
                            }
                        }
                        // An event this niri-ipc version does not know: skip it.
                        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                            log::debug!("niri: skipping unknown event: {e}");
                        }
                        Err(e) => {
                            log::warn!("niri: event stream ended: {e}");
                            break;
                        }
                    }
                }
            }
            Err(e) => log::warn!("niri: {e}"),
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn open_stream() -> io::Result<impl FnMut() -> io::Result<Event>> {
    let mut socket = Socket::connect()?;
    match socket.send(Request::EventStream)? {
        Ok(Response::Handled) => Ok(socket.read_events()),
        Ok(other) => Err(io::Error::other(format!("unexpected reply {other:?}"))),
        Err(msg) => Err(io::Error::other(msg)),
    }
}

/// Workspaces on `output`, in niri's order.
pub fn workspaces_on<'a>(state: &'a EventStreamState, output: &str) -> Vec<&'a Workspace> {
    let mut list: Vec<_> = state
        .workspaces
        .workspaces
        .values()
        .filter(|w| w.output.as_deref() == Some(output))
        .collect();
    list.sort_by_key(|w| w.idx);
    list
}

/// The window shown as active on `output`'s active workspace.
pub fn active_window_on<'a>(state: &'a EventStreamState, output: &str) -> Option<&'a Window> {
    let ws = state
        .workspaces
        .workspaces
        .values()
        .find(|w| w.is_active && w.output.as_deref() == Some(output))?;
    state.windows.windows.get(&ws.active_window_id?)
}

#[cfg(test)]
mod tests {
    use niri_ipc::{Cast, CastKind, CastTarget, KeyboardLayouts, WindowLayout};

    use super::*;

    fn inner() -> Inner {
        Inner {
            available: false,
            backend: Backend::None,
            state: RefCell::default(),
            out_of_sync: Cell::new(false),
            changed: Subscribers::default(),
        }
    }

    fn workspace(id: u64) -> Workspace {
        Workspace {
            id,
            idx: 1,
            name: None,
            output: Some("DP-1".into()),
            is_urgent: false,
            is_active: false,
            is_focused: false,
            active_window_id: None,
        }
    }

    fn layout(width: i32) -> WindowLayout {
        WindowLayout {
            pos_in_scrolling_layout: None,
            tile_size: (0.0, 0.0),
            window_size: (width, 0),
            tile_pos_in_workspace_view: None,
            window_offset_in_tile: (0.0, 0.0),
        }
    }

    fn window(id: u64) -> Window {
        Window {
            id,
            title: None,
            app_id: None,
            pid: None,
            workspace_id: Some(7),
            is_focused: false,
            is_floating: false,
            is_urgent: false,
            layout: layout(0),
            focus_timestamp: None,
        }
    }

    /// Events about workspace 7, window 8 and cast 9, and a layout switch: niri-ipc's
    /// `apply` panics on each of them while the state lacks what it refers to.
    fn events() -> Vec<Event> {
        vec![
            Event::WorkspaceActivated { id: 7, focused: true },
            Event::WorkspaceActiveWindowChanged { workspace_id: 7, active_window_id: Some(8) },
            Event::WindowLayoutsChanged { changes: vec![(8, layout(640))] },
            Event::WindowClosed { id: 8 },
            Event::KeyboardLayoutSwitched { idx: 1 },
            Event::CastStopped { stream_id: 9 },
        ]
    }

    #[test]
    fn events_about_unknown_objects_do_not_panic() {
        let inner = inner();
        for event in events() {
            inner.apply(Msg::Event(event));
        }
        assert!(inner.out_of_sync.get());
        {
            let state = inner.state.borrow();
            assert!(state.workspaces.workspaces.is_empty() && state.windows.windows.is_empty());
            assert!(state.keyboard_layouts.keyboard_layouts.is_none());
        }
        assert_eq!(inner.apply(Msg::Reset), Changed::ALL);
        assert!(!inner.out_of_sync.get());
    }

    #[test]
    fn events_about_known_objects_apply() {
        let inner = inner();
        let cast = Cast {
            stream_id: 9,
            session_id: 1,
            kind: CastKind::PipeWire,
            target: CastTarget::Nothing {},
            is_dynamic_target: false,
            is_active: true,
            pid: None,
            pw_node_id: None,
        };
        let keyboard_layouts =
            KeyboardLayouts { names: vec!["en".into(), "ru".into()], current_idx: 0 };
        for event in [
            Event::WorkspacesChanged { workspaces: vec![workspace(7)] },
            Event::WindowsChanged { windows: vec![window(8)] },
            Event::KeyboardLayoutsChanged { keyboard_layouts },
            Event::CastsChanged { casts: vec![cast] },
        ] {
            inner.apply(Msg::Event(event));
        }
        for event in events() {
            assert!(inner.apply(Msg::Event(event)).any());
        }
        assert!(!inner.out_of_sync.get());
        let state = inner.state.borrow();
        let ws = &state.workspaces.workspaces[&7];
        assert!(ws.is_active && ws.is_focused && ws.active_window_id == Some(8));
        assert!(state.windows.windows.is_empty() && state.casts.casts.is_empty());
        assert_eq!(state.keyboard_layouts.keyboard_layouts.as_ref().unwrap().current_idx, 1);
    }

    #[test]
    fn layouts_of_unknown_windows_are_dropped() {
        let inner = inner();
        inner.apply(Msg::Event(Event::WindowsChanged { windows: vec![window(8)] }));
        let changes = vec![(8, layout(640)), (10, layout(800))];
        assert!(inner.apply(Msg::Event(Event::WindowLayoutsChanged { changes })).layout);
        assert!(inner.out_of_sync.get());
        let state = inner.state.borrow();
        assert_eq!(state.windows.windows.len(), 1);
        assert_eq!(state.windows.windows[&8].layout, layout(640));
    }
}
