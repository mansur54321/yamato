//! Hyprland seen through niri's eyes: a thread reads Hyprland's event socket,
//! re-reads its state after each burst of events and feeds the differences into
//! the same niri `EventStreamState` every widget already reads. Workspaces 1–10
//! always exist here, as they did in the quickshell bar.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use niri_ipc::{
    Action, Event, KeyboardLayouts, LayoutSwitchTarget, Window, WindowLayout, Workspace,
    WorkspaceReferenceArg,
};
use serde::Deserialize;

use crate::niri::Msg;

/// Workspaces shown even while empty.
const SHOWN: i64 = 10;
/// How long a burst of events may keep arriving before the state is re-read.
const COALESCE: Duration = Duration::from_millis(12);

/// A focus change has a 5 ms display budget at 200 Hz. Drain the lines
/// already buffered with it, without waiting for a quiet spell on the socket.
fn interactive_event(name: &str) -> bool {
    matches!(name, "workspacev2" | "focusedmonv2" | "activewindowv2" | "activelayout")
}

pub fn available() -> bool {
    socket_dir().is_some()
}

fn socket_dir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|s| !s.is_empty())?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let dir = PathBuf::from(runtime).join("hypr").join(sig);
        dir.join(".socket.sock").exists().then_some(dir)
    })
    .as_ref()
}

/// One request on Hyprland's command socket.
pub fn request(cmd: &str) -> io::Result<String> {
    let dir = socket_dir().ok_or_else(|| io::Error::other("Hyprland socket not found"))?;
    let mut stream = UnixStream::connect(dir.join(".socket.sock"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(cmd.as_bytes())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Runs several commands in a single Hyprland `[[BATCH]]` round trip; falls back
/// to individual requests if the reply does not split into the expected count.
pub fn batch(cmds: &[&str]) -> io::Result<Vec<String>> {
    if cmds.len() <= 1 {
        return cmds.iter().map(|c| request(c)).collect();
    }
    let query = format!("[[BATCH]]{}", cmds.join(";"));
    if let Ok(reply) = request(&query) {
        let parts: Vec<String> = reply.split("\n\n\n").map(str::to_owned).collect();
        if parts.len() == cmds.len() {
            return Ok(parts);
        }
    }
    cmds.iter().map(|c| request(c)).collect()
}

/// The dispatchers yamato sends, in both config dialects: Hyprland 0.57 with a Lua
/// config takes `dispatch hl.dsp.focus({workspace = "2"})` where hyprlang took
/// `dispatch workspace 2`.
pub enum Dispatch<'a> {
    /// `2`, `r+1`, `name:web`.
    Workspace(&'a str),
    /// By window address (`0x…`).
    FocusWindow(&'a str),
    CloseWindow(&'a str),
    /// To a workspace without following it: (workspace, window address).
    MoveSilent(&'a str, &'a str),
    Exec(&'a str),
    Exit,
}

impl Dispatch<'_> {
    fn command(&self, lua: bool) -> String {
        if !lua {
            return match self {
                Self::Workspace(ws) => format!("dispatch workspace {ws}"),
                Self::FocusWindow(a) => format!("dispatch focuswindow address:{a}"),
                Self::CloseWindow(a) => format!("dispatch closewindow address:{a}"),
                Self::MoveSilent(ws, a) => format!("dispatch movetoworkspacesilent {ws},address:{a}"),
                Self::Exec(cmd) => format!("dispatch exec {cmd}"),
                Self::Exit => "dispatch exit".to_owned(),
            };
        }
        let window = |a: &str| lua_str(&format!("address:{a}"));
        let dsp = match self {
            Self::Workspace(ws) => format!("hl.dsp.focus({{workspace = {}}})", lua_str(ws)),
            Self::FocusWindow(a) => format!("hl.dsp.focus({{window = {}}})", window(a)),
            Self::CloseWindow(a) => format!("hl.dsp.window.close({{window = {}}})", window(a)),
            Self::MoveSilent(ws, a) => format!(
                "hl.dsp.window.move({{workspace = {}, follow = false, window = {}}})",
                lua_str(ws),
                window(a)
            ),
            Self::Exec(cmd) => format!("hl.dsp.exec_cmd({})", lua_str(cmd)),
            Self::Exit => "hl.dsp.exit()".to_owned(),
        };
        format!("dispatch {dsp}")
    }
}

/// Runs a dispatcher (blocking).
pub fn dispatch(dsp: Dispatch) -> Result<(), String> {
    command(&dsp.command(lua_config()))
}

/// A request answered with `ok` (or nothing) on success, the error text otherwise.
fn command(cmd: &str) -> Result<(), String> {
    let reply = request(cmd).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" | "" => Ok(()),
        other => Err(other.to_owned()),
    }
}

/// Whether Hyprland reads a Lua config: only then does it know `eval`.
pub fn lua_config() -> bool {
    static LUA: OnceLock<bool> = OnceLock::new();
    if let Some(&lua) = LUA.get() {
        return lua;
    }
    match request("eval return true") {
        Ok(reply) => *LUA.get_or_init(|| reply.trim() == "ok"),
        Err(_) => false,
    }
}

/// A Lua string literal.
pub fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Runs the Hyprland equivalent of a niri action (blocking).
pub fn action(action: Action) -> Result<(), String> {
    match action {
        Action::FocusWindow { id } => dispatch(Dispatch::FocusWindow(&format!("0x{id:x}"))),
        Action::FocusWorkspace { reference } => match reference {
            WorkspaceReferenceArg::Id(id) => dispatch(Dispatch::Workspace(&id.to_string())),
            WorkspaceReferenceArg::Index(idx) => dispatch(Dispatch::Workspace(&idx.to_string())),
            WorkspaceReferenceArg::Name(name) => dispatch(Dispatch::Workspace(&format!("name:{name}"))),
        },
        Action::SwitchLayout { layout } => {
            let to = match layout {
                LayoutSwitchTarget::Next => "next".to_owned(),
                LayoutSwitchTarget::Prev => "prev".to_owned(),
                LayoutSwitchTarget::Index(i) => i.to_string(),
            };
            command(&format!("switchxkblayout current {to}"))
        }
        Action::SpawnSh { command } => dispatch(Dispatch::Exec(&command)),
        Action::Quit { .. } => dispatch(Dispatch::Exit),
        other => Err(format!("not supported on Hyprland: {other:?}")),
    }
}

#[derive(Deserialize)]
struct HWorkspace {
    #[serde(default, deserialize_with = "id_or_zero")]
    id: i64,
    name: String,
    monitor: String,
    lastwindow: String,
}

#[derive(Deserialize)]
struct HMonitor {
    name: String,
    focused: bool,
    #[serde(rename = "activeWorkspace")]
    active_workspace: HRef,
}

#[derive(Deserialize)]
struct HRef {
    #[serde(default, deserialize_with = "id_or_zero")]
    id: i64,
}

/// Hyprland 0.57 gives a special workspace `"id": null`, and windows on it no id at
/// all; as 0 they fall out with the other non-positive (special) ids.
pub fn id_or_zero<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(Option::<i64>::deserialize(d)?.unwrap_or(0))
}

/// Zero-alloc deserializer for Hyprland's `fullscreen` field (bool before 0.42, integer mode since).
fn fullscreen_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    struct Visitor;
    impl serde::de::Visitor<'_> for Visitor {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("bool or integer fullscreen mode")
        }
        fn visit_bool<E>(self, v: bool) -> Result<bool, E> { Ok(v) }
        fn visit_i64<E>(self, v: i64) -> Result<bool, E> { Ok(v >= 2) }
        fn visit_u64<E>(self, v: u64) -> Result<bool, E> { Ok(v >= 2) }
    }
    d.deserialize_any(Visitor)
}

#[derive(Deserialize)]
struct HClient {
    address: String,
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    at: Option<[i32; 2]>,
    size: Option<[i32; 2]>,
    workspace: HRef,
    floating: bool,
    /// 0 none, 1 as large as the bar allows, 2 and 3 the whole screen (a bool
    /// before 0.42).
    #[serde(default, deserialize_with = "fullscreen_bool")]
    fullscreen: bool,
    pid: i64,
    class: String,
    title: String,
}

#[derive(Deserialize)]
struct HActive {
    #[serde(default)]
    address: String,
}

#[derive(Deserialize)]
struct HDevices {
    keyboards: Vec<HKeyboard>,
}

#[derive(Deserialize)]
struct HKeyboard {
    layout: String,
    #[serde(default)]
    active_layout_index: u8,
    main: bool,
}

fn get<T: for<'de> Deserialize<'de>>(what: &str) -> io::Result<T> {
    let reply = request(&format!("j/{what}"))?;
    serde_json::from_str(&reply).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{what}: {e}")))
}

fn address(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).ok().filter(|&a| a != 0)
}

/// One tracked Hyprland window in a comparable form.
#[derive(Clone, PartialEq)]
struct WinRow {
    id: u64,
    rect: Option<([i32; 2], [i32; 2])>,
    title: String,
    class: String,
    pid: i64,
    workspace: u64,
    focused: bool,
    floating: bool,
    /// Over the whole screen. niri's window has no such field: it is here so
    /// that going fullscreen is a change (features/scene asks Hyprland itself).
    fullscreen: bool,
    urgent: bool,
}

/// What the widgets see, comparable so only real changes are sent.
#[derive(Default, PartialEq)]
struct Snapshot {
    workspaces: Vec<Workspace>,
    windows: Vec<WinRow>,
    keyboard: Option<KeyboardLayouts>,
}

fn parse_json<T: for<'de> Deserialize<'de>>(what: &str, text: &str) -> io::Result<T> {
    serde_json::from_str(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{what}: {e}")))
}

fn read_keyboard() -> Option<KeyboardLayouts> {
    get::<HDevices>("devices").ok().and_then(|d| {
        let kb = d.keyboards.into_iter().find(|k| k.main)?;
        let names = kb.layout.split(',').map(layout_name).collect();
        Some(KeyboardLayouts { names, current_idx: kb.active_layout_index })
    })
}

fn snapshot(urgent: &HashSet<u64>, need_ws_win: bool, need_kb: bool, prev: &Snapshot) -> io::Result<Snapshot> {
    let (workspaces, windows) = if need_ws_win {
        let parts = batch(&["j/workspaces", "j/monitors", "j/clients", "j/activewindow"])?;
        let workspaces: Vec<HWorkspace> = parse_json("workspaces", &parts[0])?;
        let monitors: Vec<HMonitor> = parse_json("monitors", &parts[1])?;
        let clients: Vec<HClient> = parse_json("clients", &parts[2])?;
        let active: HActive =
            parse_json("activewindow", &parts[3]).unwrap_or(HActive { address: String::new() });
        let focused = address(&active.address);
        let focused_mon = monitors.iter().find(|m| m.focused).or(monitors.first());

        let mut list: Vec<Workspace> = Vec::new();
        for ws in workspaces.iter().filter(|w| w.id > 0) {
            let Some(mon) = monitors.iter().find(|m| m.name == ws.monitor) else { continue };
            let is_active = mon.active_workspace.id == ws.id;
            list.push(Workspace {
                id: ws.id as u64,
                idx: ws.id.clamp(1, 255) as u8,
                name: (ws.name != ws.id.to_string()).then(|| ws.name.clone()),
                output: Some(ws.monitor.clone()),
                is_urgent: false,
                is_active,
                is_focused: is_active && mon.focused,
                active_window_id: address(&ws.lastwindow),
            });
        }
        if let Some(mon) = focused_mon {
            for id in 1..=SHOWN {
                if !list.iter().any(|w| w.id == id as u64) {
                    list.push(Workspace {
                        id: id as u64,
                        idx: id as u8,
                        name: None,
                        output: Some(mon.name.clone()),
                        is_urgent: false,
                        is_active: false,
                        is_focused: false,
                        active_window_id: None,
                    });
                }
            }
        }
        list.sort_by_key(|w| w.id);

        let windows = clients
            .iter()
            .filter(|c| c.mapped && c.workspace.id > 0)
            .filter_map(|c| {
                let id = address(&c.address)?;
                Some(WinRow {
                    id,
                    rect: c.at.zip(c.size).filter(|_| !c.hidden),
                    title: c.title.clone(),
                    class: c.class.clone(),
                    pid: c.pid,
                    workspace: c.workspace.id as u64,
                    focused: focused == Some(id),
                    floating: c.floating,
                    fullscreen: c.fullscreen,
                    urgent: urgent.contains(&id),
                })
            })
            .collect();
        (list, windows)
    } else {
        (prev.workspaces.clone(), prev.windows.clone())
    };

    let keyboard = if need_kb { read_keyboard() } else { prev.keyboard.clone() };
    Ok(Snapshot { workspaces, windows, keyboard })
}

/// xkb layout code → the name niri would report (the bar shortens it again).
fn layout_name(code: &str) -> String {
    match code.trim() {
        "us" => "English (US)".into(),
        "gb" => "English (UK)".into(),
        "ru" => "Russian".into(),
        "kz" => "Kazakh".into(),
        "ua" => "Ukrainian".into(),
        "de" => "German".into(),
        "jp" => "Japanese".into(),
        other => other.to_owned(),
    }
}

fn window(w: &WinRow) -> Window {
    Window {
        id: w.id,
        title: Some(w.title.clone()),
        app_id: Some(w.class.clone()),
        pid: i32::try_from(w.pid).ok(),
        workspace_id: Some(w.workspace),
        is_focused: w.focused,
        is_floating: w.floating,
        is_urgent: w.urgent,
        layout: WindowLayout {
            pos_in_scrolling_layout: None,
            tile_size: (0.0, 0.0),
            window_size: w.rect.map_or((0, 0), |(_, [x, y])| (x, y)),
            tile_pos_in_workspace_view: w.rect.map(|([x, y], _)| (f64::from(x), f64::from(y))),
            window_offset_in_tile: (0.0, 0.0),
        },
        focus_timestamp: None,
    }
}

/// Sends what differs between `old` and `new`; false once the receiver is gone.
fn send_diff(tx: &async_channel::Sender<Msg>, old: &Snapshot, new: &Snapshot) -> bool {
    let mut events = Vec::new();
    if old.workspaces != new.workspaces {
        events.push(Event::WorkspacesChanged { workspaces: new.workspaces.clone() });
    }
    if old.windows != new.windows {
        events.push(Event::WindowsChanged { windows: new.windows.iter().map(window).collect() });
    }
    if old.keyboard != new.keyboard
        && let Some(kb) = &new.keyboard
    {
        events.push(Event::KeyboardLayoutsChanged { keyboard_layouts: kb.clone() });
    }
    events.into_iter().all(|e| tx.send_blocking(Msg::Event(e)).is_ok())
}

/// Classifies an event line into (affects_ws_or_windows, affects_keyboard).
/// Ignores layer-shell open/close and duplicate v1/v2 lines so opening a panel
/// or notification toast never triggers a full Hyprland IPC snapshot.
fn classify(name: &str) -> (bool, bool) {
    match name {
        "activelayout" => (false, true),
        "submap" | "screencast" | "bell" | "minimized" | "configreloaded" | "pin"
        | "ignoregrouplock" | "lockgroups" | "changefloatingmode"
        | "openlayer" | "closelayer" | "windowtitle" | "workspace" | "focusedmon"
        | "movewindow" | "activewindow" | "togglegroup" | "moveintogroup"
        | "moveoutofgroup" => (false, false),
        _ => (true, false),
    }
}

/// Event thread: keeps the socket open, reconnecting after errors, until the main
/// loop drops the receiver.
pub fn read_stream(tx: async_channel::Sender<Msg>) {
    loop {
        if let Err(e) = stream_once(&tx) {
            log::warn!("hyprland: {e}");
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn stream_once(tx: &async_channel::Sender<Msg>) -> io::Result<()> {
    const MAX_COALESCE: Duration = Duration::from_millis(50);
    let dir = socket_dir().ok_or_else(|| io::Error::other("socket not found"))?;
    let stream = UnixStream::connect(dir.join(".socket2.sock"))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    if tx.send_blocking(Msg::Reset).is_err() {
        return Ok(());
    }
    let mut urgent = HashSet::new();
    let mut last = Snapshot::default();
    let mut dirty_ws_win = true;
    let mut dirty_kb = true;
    let mut interactive = false;
    let mut dirty_since: Option<std::time::Instant> = Some(std::time::Instant::now());
    let mut line = Vec::new();
    loop {
        let dirty = dirty_ws_win || dirty_kb;
        if dirty && ((interactive && reader.buffer().is_empty()) || dirty_since.is_some_and(|t| t.elapsed() >= MAX_COALESCE)) {
            let new = snapshot(&urgent, dirty_ws_win, dirty_kb, &last)?;
            if !send_diff(tx, &last, &new) {
                return Ok(());
            }
            last = new;
            dirty_ws_win = false;
            dirty_kb = false;
            interactive = false;
            dirty_since = None;
            continue;
        }
        if dirty {
            // Let the rest of a burst arrive first: one re-read for a whole
            // workspace switch, not one per event.
            stream.set_read_timeout(Some(COALESCE))?;
        } else {
            stream.set_read_timeout(None)?;
        }
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Err(io::Error::other("event socket closed")),
            Ok(_) if line.ends_with(b"\n") => {
                let text = String::from_utf8_lossy(&line);
                let (name, data) = text.trim_end().split_once(">>").unwrap_or((&text, ""));
                let mut handled_incrementally = false;
                match name {
                    "configreloaded" => {
                        if tx.send_blocking(Msg::ConfigReloaded).is_err() { return Ok(()); }
                    }
                    "urgent" => {
                        urgent.extend(address(data));
                    }
                    "activewindowv2" => {
                        if let Some(a) = address(data) {
                            urgent.remove(&a);
                        }
                    }
                    "closewindow" => {
                        if let Some(a) = address(data) {
                            urgent.remove(&a);
                        }
                    }
                    "windowtitlev2" if !dirty_ws_win => {
                        if let Some((addr_s, title)) = data.split_once(',')
                            && let Some(id) = address(addr_s)
                            && let Some(w) = last.windows.iter_mut().find(|w| w.id == id)
                        {
                            if w.title != title {
                                w.title = title.to_owned();
                                if tx.send_blocking(Msg::Event(Event::WindowOpenedOrChanged { window: window(w) })).is_err() {
                                    return Ok(());
                                }
                            }
                            handled_incrementally = true;
                        }
                    }
                    "activelayout" if !dirty_kb => {
                        if let Some((_, layout_s)) = data.split_once(',')
                            && let Some(kb) = last.keyboard.as_mut()
                        {
                            let mapped = layout_name(layout_s);
                            if let Some(idx) = kb.names.iter().position(|n| n == layout_s || n == &mapped) {
                                let idx = idx as u8;
                                if kb.current_idx != idx {
                                    kb.current_idx = idx;
                                    if tx.send_blocking(Msg::Event(Event::KeyboardLayoutSwitched { idx })).is_err() {
                                        return Ok(());
                                    }
                                }
                                handled_incrementally = true;
                            }
                        }
                    }
                    _ => {}
                }
                if !handled_incrementally {
                    let (ws_win, kb) = classify(name);
                    interactive |= interactive_event(name);
                    if (ws_win || kb) && dirty_since.is_none() {
                        dirty_since = Some(std::time::Instant::now());
                    }
                    dirty_ws_win |= ws_win;
                    dirty_kb |= kb;
                }
                line.clear();
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                let new = snapshot(&urgent, dirty_ws_win, dirty_kb, &last)?;
                if !send_diff(tx, &last, &new) {
                    return Ok(());
                }
                last = new;
                dirty_ws_win = false;
                dirty_kb = false;
                interactive = false;
                dirty_since = None;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_workspace_without_id() {
        let ws: Vec<HWorkspace> = serde_json::from_str(
            r#"[{"id":1,"name":"1","monitor":"DP-1","lastwindow":"0x0"},
                {"id":null,"name":"special:yamato","monitor":"DP-1","lastwindow":"0x0"}]"#,
        )
        .unwrap();
        assert_eq!(ws.iter().map(|w| w.id).collect::<Vec<_>>(), [1, 0]);
        let r: HRef = serde_json::from_str(r#"{"address":"special:yamato","type":"special"}"#).unwrap();
        assert_eq!(r.id, 0);
    }

    #[test]
    fn both_dialects() {
        let mv = Dispatch::MoveSilent("3", "0x55aa");
        assert_eq!(mv.command(false), "dispatch movetoworkspacesilent 3,address:0x55aa");
        assert_eq!(
            mv.command(true),
            r#"dispatch hl.dsp.window.move({workspace = "3", follow = false, window = "address:0x55aa"})"#
        );
        assert_eq!(Dispatch::Workspace("r+1").command(true), r#"dispatch hl.dsp.focus({workspace = "r+1"})"#);
        assert_eq!(
            Dispatch::Exec(r#"notify-send "a\b""#).command(true),
            r#"dispatch hl.dsp.exec_cmd("notify-send \"a\\b\"")"#
        );
    }

    #[test]
    fn addresses_parse() {
        assert_eq!(address("0x55572926eb90"), Some(0x55572926eb90));
        assert_eq!(address("0x0"), None);
        assert_eq!(address(""), None);
    }

    #[test]
    fn layout_names_shorten_back() {
        assert_eq!(layout_name("us"), "English (US)");
        assert_eq!(layout_name(" ru"), "Russian");
        assert_eq!(layout_name("fr"), "fr");
    }

    #[test]
    fn latency_sensitive_events_skip_the_quiet_period() {
        for name in ["workspacev2", "activewindowv2", "activelayout", "focusedmonv2"] {
            assert!(interactive_event(name));
            assert_ne!(classify(name), (false, false));
        }
        for name in ["windowtitlev2", "openlayer", "movewindowv2", "workspace"] {
            assert!(!interactive_event(name));
        }
    }

    #[test]
    fn event_classification_ignores_layers_and_isolates_keyboard() {
        assert_eq!(classify("openlayer"), (false, false));
        assert_eq!(classify("closelayer"), (false, false));
        assert_eq!(classify("activelayout"), (false, true));
        assert_eq!(classify("workspacev2"), (true, false));
        assert_eq!(classify("activewindowv2"), (true, false));
        // The scene stands still under a fullscreen window.
        assert_eq!(classify("fullscreen"), (true, false));
    }
}

