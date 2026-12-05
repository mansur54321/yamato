//! The "keys" panel: ii's cheatsheet. A card with a Keybinds tab, parsed from the
//! Hyprland keybinds.conf files the way ii's get_keybinds.py does (re-read on each
//! opening), and an Elements tab with the periodic table. niri has its own hotkey
//! overlay.

mod elements;

use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::niri::Backend;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

/// (icon, label) of the tabs, as in ii's Cheatsheet.qml.
const TABS: [(&str, &str); 2] = [("keyboard", "Keybinds"), ("experiment", "Elements")];
/// ii's `cheatsheet.superKey`.
const SUPER_KEY: &str = "\u{e8e5}";
/// Keys shown without a keycap of their own (ii's keyBlacklist).
const KEY_BLACKLIST: [&str; 1] = ["Super_L"];

#[derive(Clone, Debug, Default, PartialEq)]
struct Section {
    name: String,
    binds: Vec<Bind>,
    children: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq)]
struct Bind {
    mods: Vec<String>,
    key: String,
    comment: String,
}

pub fn init(shell: &Shell) {
    if shell.niri().backend() == Backend::Hyprland || util::is_test() {
        shell.register_panel("keys", build);
    }
}

fn build(shell: &Shell) -> Panel {
    let tabs = gtk::Box::builder().css_classes(["ii-toolbar", "keys-tabs"]).halign(gtk::Align::Center).build();
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .margin_top(5)
        .css_classes(["keys-pages"])
        .build();
    let keybinds = gtk::ScrolledWindow::builder().propagate_natural_width(true).propagate_natural_height(true).build();
    let table = gtk::ScrolledWindow::builder()
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .child(&periodic_table())
        .build();
    stack.add_named(&keybinds, Some("0"));
    stack.add_named(&table, Some("1"));

    let buttons: Vec<gtk::Button> = TABS
        .iter()
        .enumerate()
        .map(|(i, (icon, title))| {
            let inner = gtk::Box::builder().spacing(6).build();
            inner.append(&util::icon(icon));
            inner.append(&gtk::Label::new(Some(title)));
            let button = gtk::Button::builder().child(&inner).css_classes(["ii-tab"]).build();
            let s = stack.clone();
            button.connect_clicked(move |_| s.set_visible_child_name(&i.to_string()));
            tabs.append(&button);
            button
        })
        .collect();
    let mark = buttons.clone();
    stack.connect_visible_child_name_notify(move |s| {
        let current = s.visible_child_name().unwrap_or_default();
        for (i, b) in mark.iter().enumerate() {
            if current == i.to_string() {
                b.add_css_class("current");
            } else {
                b.remove_css_class("current");
            }
        }
    });
    buttons[0].add_css_class("current");

    let search = gtk::Entry::builder()
        .placeholder_text("Filter keybinds…")
        .css_classes(["set-entry", "keys-search"])
        .halign(gtk::Align::Center)
        .width_chars(28)
        .build();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["keys-column"])
        .build();
    column.append(&tabs);
    column.append(&search);
    column.append(&stack);

    let close = gtk::Button::builder()
        .child(&util::icon("close"))
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(20)
        .margin_end(20)
        .css_classes(["keys-close"])
        .build();
    util::set_pointer(&close);
    let root = gtk::Overlay::builder().child(&column).css_classes(["keys-root"]).build();
    root.add_overlay(&close);

    let panel = Panel::new(shell, "keys", Placement::Center, Reveal::Fade, &root);
    let p = panel.clone();
    close.connect_clicked(move |_| p.close());

    let all_columns: std::rc::Rc<std::cell::RefCell<Vec<Section>>> = std::rc::Rc::default();
    let (kb_ref, cols_ref) = (keybinds.clone(), all_columns.clone());
    search.connect_changed(move |entry| {
        let q = entry.text().trim().to_lowercase();
        let cols = cols_ref.borrow();
        let filtered = filter_columns(&cols, &q);
        kb_ref.set_child(Some(&keybind_columns(&filtered)));
    });
    let s_vis = search.clone();
    stack.connect_visible_child_name_notify(move |s| {
        s_vis.set_visible(s.visible_child_name().as_deref() == Some("0"));
    });

    // Ctrl+PgDn/PgUp step through the tabs, Ctrl+Tab/Ctrl+Shift+Tab wrap around.
    // Esc clears a non-empty search before closing the panel.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (s, search_key) = (stack.clone(), search.clone());
    keys.connect_key_pressed(move |_, key, _, state| {
        if key == gdk::Key::Escape && !search_key.text().is_empty() {
            search_key.set_text("");
            return glib::Propagation::Stop;
        }
        if !state.contains(gdk::ModifierType::CONTROL_MASK) {
            return glib::Propagation::Proceed;
        }
        let current = tab_index(&s);
        let next = match key {
            gdk::Key::Page_Down => (current + 1).min(TABS.len() - 1),
            gdk::Key::Page_Up => current.saturating_sub(1),
            gdk::Key::Tab => (current + 1) % TABS.len(),
            gdk::Key::ISO_Left_Tab => (current + TABS.len() - 1) % TABS.len(),
            _ => return glib::Propagation::Proceed,
        };
        s.set_visible_child_name(&next.to_string());
        glib::Propagation::Stop
    });
    panel.window().add_controller(keys);

    // The wheel over the tab bar switches tabs.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let s = stack.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let current = tab_index(&s);
        let next = if dy > 0.0 { (current + 1).min(TABS.len() - 1) } else { current.saturating_sub(1) };
        s.set_visible_child_name(&next.to_string());
        glib::Propagation::Stop
    });
    tabs.add_controller(scroll);

    let (window, search_open, cols_open) = (panel.window().clone(), search.clone(), all_columns);
    panel.connect_opened(move || {
        let config = glib::user_config_dir().join("hypr");
        let mut columns = Vec::new();
        for file in ["hyprland/keybinds.conf", "custom/keybinds.conf"] {
            if let Ok(text) = std::fs::read_to_string(config.join(file)) {
                columns.extend(parse(&text).children);
            }
        }
        // Also pick up Hyprland 0.57 Lua bindings (yamato/desktop-test.lua + hyprland.lua).
        let lua_paths = [
            crate::util::config_dir().join("desktop-test.lua"),
            config.join("hyprland.lua"),
        ];
        let mut lua_sections = Vec::new();
        for path in lua_paths {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let binds = parse_lua_binds(&text);
                if !binds.is_empty() {
                    lua_sections.push(Section { name: title, binds, children: Vec::new() });
                }
            }
        }
        if !lua_sections.is_empty() {
            columns.push(Section { name: "Lua".into(), binds: Vec::new(), children: lua_sections });
        }
        *cols_open.borrow_mut() = columns.clone();
        search_open.set_text("");
        keybinds.set_child(Some(&keybind_columns(&columns)));
        // As large as the content, but never past the screen.
        let (w, h) = window
            .surface()
            .and_then(|s| gdk::Display::default()?.monitor_at_surface(&s))
            .map(|m| (m.geometry().width(), m.geometry().height()))
            .unwrap_or((1920, 1080));
        for page in [&keybinds, &table] {
            page.set_max_content_width(w - 120);
            page.set_max_content_height(h - 220);
        }
        search_open.grab_focus();
    });
    panel
}

fn filter_columns(columns: &[Section], query: &str) -> Vec<Section> {
    if query.is_empty() {
        return columns.to_vec();
    }
    columns
        .iter()
        .filter_map(|col| {
            let children: Vec<Section> = col
                .children
                .iter()
                .filter_map(|sec| {
                    let binds: Vec<Bind> = sec
                        .binds
                        .iter()
                        .filter(|b| {
                            b.comment.to_lowercase().contains(query)
                                || chord(b).to_lowercase().contains(query)
                                || sec.name.to_lowercase().contains(query)
                        })
                        .cloned()
                        .collect();
                    (!binds.is_empty()).then(|| Section { name: sec.name.clone(), binds, children: Vec::new() })
                })
                .collect();
            (!children.is_empty()).then(|| Section { name: col.name.clone(), binds: Vec::new(), children })
        })
        .collect()
}

fn tab_index(stack: &gtk::Stack) -> usize {
    stack.visible_child_name().and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// ii's CheatsheetKeybinds: a row of columns, each a column of the sections under
/// a `#!` heading; binds outside such a heading are not shown, as in ii.
fn keybind_columns(columns: &[Section]) -> gtk::Box {
    let row = gtk::Box::builder().spacing(20).css_classes(["keys-binds"]).build();
    for column in columns {
        let sections = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(20).build();
        for section in &column.children {
            let block = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(7).build();
            block.append(&gtk::Label::builder().label(&section.name).xalign(0.0).css_classes(["keys-title"]).build());
            let grid = gtk::Grid::builder().row_spacing(4).column_spacing(4).build();
            for (i, bind) in section.binds.iter().enumerate() {
                let cap = gtk::Label::builder()
                    .label(chord(bind))
                    .halign(gtk::Align::Start)
                    .valign(gtk::Align::Center)
                    .css_classes(["keys-cap"])
                    .build();
                grid.attach(&cap, 0, i as i32, 1, 1);
                let comment = gtk::Label::builder().label(&bind.comment).xalign(0.0).css_classes(["keys-comment"]).build();
                grid.attach(&comment, 1, i as i32, 1, 1);
            }
            block.append(&grid);
            sections.append(&block);
        }
        row.append(&sections);
    }
    row
}

/// One keycap with the mods and the key, substituted like ii with splitButtons off.
fn chord(bind: &Bind) -> String {
    let mut text = bind.mods.iter().map(|m| substitute(m)).collect::<Vec<_>>().join(" ");
    if !KEY_BLACKLIST.contains(&bind.key.as_str()) {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(substitute(&bind.key));
    }
    text
}

fn substitute(key: &str) -> &str {
    match key {
        "Super" => SUPER_KEY,
        "mouse_up" => "Scroll ↓",
        "mouse_down" => "Scroll ↑",
        "mouse:272" => "LMB",
        "mouse:273" => "RMB",
        "mouse:275" => "MouseBack",
        "Slash" => "/",
        "Hash" => "#",
        "Return" => "Enter",
        other => other,
    }
}

/// ii's CheatsheetPeriodicTable: 70 px tiles 6 px apart, a 20 px gap before the
/// lanthanides and actinides.
fn periodic_table() -> gtk::Box {
    let table = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(gtk::Align::Center)
        .css_classes(["keys-table"])
        .build();
    let row = |cells: &[elements::Element]| {
        let row = gtk::Box::builder().spacing(6).build();
        for cell in cells {
            row.append(&element_tile(cell));
        }
        row
    };
    for cells in elements::ELEMENTS {
        table.append(&row(cells));
    }
    table.append(&gtk::Box::builder().height_request(20).build());
    for cells in elements::SERIES {
        table.append(&row(cells));
    }
    table
}

fn element_tile(&(name, symbol, number, weight): &elements::Element) -> gtk::Widget {
    if number == 0 {
        return gtk::Box::builder().width_request(70).height_request(70).build().upcast();
    }
    let small = |text: &str, h: gtk::Align, v: gtk::Align| {
        gtk::Label::builder().label(text).halign(h).valign(v).css_classes(["keys-element-small"]).build()
    };
    let tile = gtk::Overlay::builder()
        .width_request(70)
        .height_request(70)
        .css_classes(["keys-element"])
        .child(&gtk::Label::builder().label(symbol).css_classes(["keys-element-symbol"]).build())
        .build();
    tile.add_overlay(&small(&number.to_string(), gtk::Align::Start, gtk::Align::Start));
    tile.add_overlay(&small(weight, gtk::Align::End, gtk::Align::Start));
    tile.add_overlay(&small(name, gtk::Align::Center, gtk::Align::End));
    tile.set_tooltip_text(Some(name));
    tile.upcast()
}

/// Parses documented bindings from Hyprland Lua configs (`{ "SUPER + D", "...", "desc" }`
/// and `hl.bind("SUPER + L", ..., { description = "Lock" })`).
fn parse_lua_binds(text: &str) -> Vec<Bind> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("--") {
            continue;
        }
        // Table rows in desktop-test.lua: `{ "SUPER + D", "cmd", "Description" },`
        if line.starts_with('{') {
            let strings = quoted_strings(line);
            if strings.len() >= 3
                && let Some(bind) = lua_combo_to_bind(&strings[0], &strings[2])
            {
                out.push(bind);
            }
            continue;
        }
        // Direct calls in hyprland.lua: `hl.bind("SUPER + L", ..., { description = "Lock" })`
        if line.starts_with("hl.bind(")
            && let Some(desc_idx) = line.find("description")
            && let Some(combo) = quoted_strings(line).into_iter().next()
            && let Some(desc) = quoted_strings(&line[desc_idx..]).into_iter().next()
            && let Some(bind) = lua_combo_to_bind(&combo, &desc)
        {
            out.push(bind);
        }
    }
    out
}

fn quoted_strings(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut buf = String::new();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(esc) = chars.next() {
                        buf.push(esc);
                    }
                } else if ch == '"' {
                    break;
                } else {
                    buf.push(ch);
                }
            }
            out.push(buf);
        }
    }
    out
}

fn lua_combo_to_bind(combo: &str, comment: &str) -> Option<Bind> {
    let mut parts: Vec<String> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.to_ascii_uppercase().as_str() {
            "SUPER" => "Super".to_owned(),
            "CTRL" => "Ctrl".to_owned(),
            "ALT" => "Alt".to_owned(),
            "SHIFT" => "Shift".to_owned(),
            _ => s.to_owned(),
        })
        .collect();
    let key = parts.pop()?;
    Some(Bind { mods: parts, key, comment: comment.to_owned() })
}

/// get_keybinds.py: `#!`, `##!`… headings nest by the number of `#`, binds belong
/// to the innermost heading, `# [hidden]` binds are dropped.
fn parse(text: &str) -> Section {
    let lines: Vec<&str> = text.lines().collect();
    let mut root = Section::default();
    read_section(&lines, &mut 0, &mut root, 0);
    root
}

fn read_section(lines: &[&str], at: &mut usize, section: &mut Section, scope: usize) {
    while let Some(&line) = lines.get(*at) {
        if let Some(depth) = heading(line) {
            if depth <= scope {
                return;
            }
            *at += 1;
            let mut child = Section { name: line[depth + 1..].trim().to_owned(), ..Default::default() };
            read_section(lines, at, &mut child, depth);
            section.children.push(child);
            continue;
        }
        if (line.starts_with("#/#") || line.trim_start().starts_with("bind"))
            && let Some(bind) = parse_bind(line)
        {
            section.binds.push(bind);
        }
        *at += 1;
    }
}

/// The depth of a `#…#!` heading: the number of `#`.
fn heading(line: &str) -> Option<usize> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    (hashes > 0 && line[hashes..].starts_with('!')).then_some(hashes)
}

fn parse_bind(line: &str) -> Option<Bind> {
    let (_, rest) = line.split_once('=')?;
    let (keys, comment) = match rest.split_once('#') {
        Some((keys, comment)) => (keys, Some(comment.trim())),
        None => (rest, None),
    };
    let mut parts = keys.splitn(5, ',').map(str::trim);
    let (mods, key, dispatcher) = (parts.next()?, parts.next()?, parts.next()?);
    let params: String = parts.collect();
    let comment = match comment {
        Some(c) if c.starts_with("[hidden]") => return None,
        Some(c) => c.to_owned(),
        None => describe(dispatcher, &params),
    };
    let mods = mods.split(['+', ' ']).filter(|m| m.chars().count() > 1).map(str::to_owned).collect();
    Some(Bind { mods, key: key.to_owned(), comment })
}

/// get_keybinds.py's autogenerate_comment, for binds without a comment.
fn describe(dispatcher: &str, params: &str) -> String {
    let direction = |p: &str| match p {
        "l" => "left",
        "r" => "right",
        "u" => "up",
        "d" => "down",
        _ => "null",
    };
    match dispatcher {
        "resizewindow" => "Resize window".into(),
        "movewindow" if params.is_empty() => "Move window".into(),
        "movewindow" => format!("Window: move in {} direction", direction(params)),
        "pin" => "Window: pin (show on all workspaces)".into(),
        "splitratio" => format!("Window split ratio {params}"),
        "togglefloating" => "Float/unfloat window".into(),
        "resizeactive" => format!("Resize window by {params}"),
        "killactive" => "Close window".into(),
        "fullscreen" => format!(
            "Toggle {}",
            match params {
                "0" => "fullscreen",
                "1" => "maximization",
                "2" => "fullscreen on Hyprland's side",
                _ => "null",
            }
        ),
        "fakefullscreen" => "Toggle fake fullscreen".into(),
        "workspace" => match params {
            "+1" => "Workspace: focus right".into(),
            "-1" => "Workspace: focus left".into(),
            p => format!("Focus workspace {p}"),
        },
        "movefocus" => format!("Window: move focus {}", direction(params)),
        "swapwindow" => format!("Window: swap in {} direction", direction(params)),
        "movetoworkspace" => match params {
            "+1" => "Window: move to right workspace (non-silent)".into(),
            "-1" => "Window: move to left workspace (non-silent)".into(),
            p => format!("Window: move to workspace {p} (non-silent)"),
        },
        // ii says "right" for -1 too.
        "movetoworkspacesilent" => match params {
            "+1" | "-1" => "Window: move to right workspace".into(),
            p => format!("Window: move to workspace {p}"),
        },
        "togglespecialworkspace" => "Workspace: toggle special".into(),
        "exec" => format!("Execute: {params}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lua_keybinds() {
        let lua = r#"
-- comment
    { "SUPER + D", "yamato-msg overview toggle", "Toggle overview/launcher" },
hl.bind("SUPER + L", exec("yamato-lock"), { description = "Lock" })
"#;
        let binds = parse_lua_binds(lua);
        assert_eq!(binds.len(), 2);
        assert_eq!((binds[0].mods.as_slice(), binds[0].key.as_str(), binds[0].comment.as_str()), (&["Super".to_string()][..], "D", "Toggle overview/launcher"));
        assert_eq!((binds[1].key.as_str(), binds[1].comment.as_str()), ("L", "Lock"));
    }

    const CONF: &str = "\
bind = Super, Q, killactive, # before any heading
#!
##! Shell
bindd = Super, V, Clipboard history, global, quickshell:clip # Clipboard history
bind = Super, B, global, quickshell:sidebarLeftToggle # [hidden]
##! Window
bind = Super+Shift, Left, movewindow, l
#/# bind = Super, mouse_up, workspace, +1
#!
##! Apps
bind = Super, Return, exec, kitty
";

    #[test]
    fn headings_nest_like_get_keybinds() {
        let root = parse(CONF);
        assert_eq!(root.binds[0].comment, "before any heading");
        assert_eq!(root.children.len(), 2);
        let shell = &root.children[0].children;
        assert_eq!(shell.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Shell", "Window"]);
        assert_eq!(shell[0].binds.len(), 1, "the [hidden] bind is dropped");
        assert_eq!(shell[0].binds[0].comment, "Clipboard history");
        assert_eq!(shell[1].binds[0].comment, "Window: move in left direction");
        assert_eq!(shell[1].binds[1].comment, "Workspace: focus right");
        assert_eq!(root.children[1].children[0].binds[0].comment, "Execute: kitty");
    }

    #[test]
    fn chords_are_substituted() {
        let root = parse(CONF);
        let window = &root.children[0].children[1].binds;
        assert_eq!(window[0].mods, ["Super", "Shift"]);
        assert_eq!(chord(&window[0]), format!("{SUPER_KEY} Shift Left"));
        assert_eq!(chord(&window[1]), format!("{SUPER_KEY} Scroll ↓"));
        let blacklisted = Bind { mods: vec!["Super".into()], key: "Super_L".into(), comment: String::new() };
        assert_eq!(chord(&blacklisted), SUPER_KEY);
    }

    #[test]
    fn periodic_table_rows_are_full() {
        let rows = || elements::ELEMENTS.iter().chain(elements::SERIES).copied();
        assert!(rows().all(|r| r.len() == 18));
        let count = rows().flatten().filter(|e| e.2 > 0).count();
        assert!(count >= 118, "{count} elements");
    }
}
