//! The keys panel uses Hyprland's active bindings or niri's public overlay titles.

mod elements;

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::LayerShell;

use crate::app::Shell;
use crate::niri::Backend;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

/// (icon, label) of the tabs, as in ii's Cheatsheet.qml.
const TABS: [(&str, &str); 2] = [("keyboard", m!("Keys")), ("experiment", m!("Elements"))];
/// ii's `cheatsheet.superKey`.
const SUPER_KEY: &str = "Super";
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
    shell.register_panel("keys", build);
}

fn build(shell: &Shell) -> Panel {
    let tabs = gtk::Box::builder().css_classes(["ii-toolbar", "keys-tabs"]).halign(gtk::Align::Center).build();
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .hhomogeneous(false)
        .vhomogeneous(false)
        .margin_top(5)
        .css_classes(["keys-pages"])
        .build();
    let keybinds = gtk::ScrolledWindow::builder().propagate_natural_width(true).propagate_natural_height(true).build();
    let table = gtk::ScrolledWindow::builder()
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .build();
    stack.add_named(&keybinds, Some("0"));
    stack.add_named(&table, Some("1"));

    let buttons: Vec<gtk::Button> = TABS
        .iter()
        .enumerate()
        .map(|(i, (icon, title))| {
            let inner = gtk::Box::builder().spacing(6).build();
            inner.append(&util::icon(icon));
            inner.append(&gtk::Label::new(Some(crate::i18n::tr(title))));
            let button = gtk::Button::builder().child(&inner).css_classes(["ii-tab"]).build();
            let s = stack.clone();
            button.connect_clicked(move |_| s.set_visible_child_name(&i.to_string()));
            tabs.append(&button);
            button
        })
        .collect();
    let mark = buttons.clone();
    let table_lazy = table.clone();
    stack.connect_visible_child_name_notify(move |s| {
        let current = s.visible_child_name().unwrap_or_default();
        if current == "1" && table_lazy.child().is_none() {
            table_lazy.set_child(Some(&periodic_table()));
        }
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
        .placeholder_text(t!("Key or action"))
        .css_classes(["set-entry", "keys-search"])
        .halign(gtk::Align::Center)
        .width_chars(35)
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
    let index: std::rc::Rc<std::cell::RefCell<Option<KeybindIndex>>> = std::rc::Rc::default();
    let idx_search = index.clone();
    search.connect_changed(move |entry| {
        let q = entry.text().trim().to_lowercase();
        if let Some(idx) = idx_search.borrow().as_ref() {
            idx.apply_filter(&q);
        }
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

    let (window, search_open, cols_open, idx_open) = (panel.window().clone(), search.clone(), all_columns.clone(), index.clone());
    let live = shell.niri().backend() == Backend::Hyprland;
    let generation = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let (kb_open, table_open, gen_open) = (keybinds.clone(), table.clone(), generation.clone());
    panel.connect_opened(move || {
        search_open.set_text("");
        let request = gen_open.get().wrapping_add(1);
        gen_open.set(request);
        let (seq, cols, idx, search, view) =
            (gen_open.clone(), cols_open.clone(), idx_open.clone(), search_open.clone(), kb_open.clone());
        glib::spawn_future_local(async move {
            let Ok(columns) = gtk::gio::spawn_blocking(move || read_bindings(live)).await else { return };
            if seq.get() != request || (view.child().is_some() && *cols.borrow() == columns) { return; }
            let query = search.text().trim().to_lowercase();
            let (root, built) = keybind_columns(&columns);
            built.apply_filter(&query);
            view.set_child(Some(&root));
            *idx.borrow_mut() = Some(built);
            *cols.borrow_mut() = columns;
        });
        // As large as the content, but never past the screen.
        let (w, h) = window
            .monitor()
            .map(|m| (m.geometry().width(), m.geometry().height()))
            .unwrap_or((1920, 1080));
        for page in [&kb_open, &table_open] {
            page.set_max_content_width((w - 120).max(280));
            page.set_max_content_height((h - 245).max(120));
        }
        search_open.grab_focus();
    });
    panel.connect_hidden(move || {
        generation.set(generation.get().wrapping_add(1));
        keybinds.set_child(gtk::Widget::NONE);
        table.set_child(gtk::Widget::NONE);
        all_columns.borrow_mut().clear();
        index.borrow_mut().take();
        util::trim_heap();
    });
    panel
}

/// A niri config together with the files it includes (`include "yamato.kdl"`),
/// so the shell's own shortcuts are listed next to the user's.
fn niri_config(path: &std::path::Path, depth: u8) -> String {
    let Ok(mut text) = std::fs::read_to_string(path) else { return String::new() };
    if depth == 0 { return text; }
    let includes: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("include "))
        .filter_map(|line| quoted_strings(line).into_iter().next())
        .collect();
    for name in includes {
        let file = match name.strip_prefix("~/") {
            Some(rest) => glib::home_dir().join(rest),
            None => path.parent().unwrap_or(std::path::Path::new("")).join(&name),
        };
        text.push('\n');
        text.push_str(&niri_config(&file, depth - 1));
    }
    text
}

/// The Lua files that bind the shell's shortcuts under Hyprland: the packaged
/// `hypr/yamato.lua` and any table of the user's own next to config.toml.
fn lua_bind_files() -> Vec<std::path::PathBuf> {
    let mut files = vec![glib::user_config_dir().join("hypr/yamato.lua")];
    if let Ok(dir) = std::fs::read_dir(crate::util::config_dir()) {
        let mut own: Vec<_> =
            dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "lua")).collect();
        own.sort();
        files.extend(own);
    }
    files
}

fn local_lua_binds() -> Vec<Bind> {
    lua_bind_files().iter().filter_map(|path| std::fs::read_to_string(path).ok()).flat_map(|s| parse_lua_binds(&s)).collect()
}

/// A Lua desktop may still have the old .conf files on disk. Only show
/// bindings the compositor actually registered, without command arguments.
fn read_bindings(live: bool) -> Vec<Section> {
    if !live {
        let path = std::env::var_os("NIRI_CONFIG").map(std::path::PathBuf::from)
            .unwrap_or_else(|| glib::user_config_dir().join("niri/config.kdl"));
        return niri_columns(&niri_config(&path, 3));
    }
    let config = glib::user_config_dir().join("hypr");
    if let Ok(reply) = crate::hypr::request("j/binds") {
        let mut local = local_lua_binds();
        // Shortcuts for the shell that live in the user's own Hyprland files.
        let mut own = vec![config.join("hyprland.lua")];
        for dir in std::fs::read_dir(&config).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            own.extend(std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()));
        }
        for path in own.iter().filter(|p| p.extension().is_some_and(|e| e == "lua")) {
            if let Ok(lua) = std::fs::read_to_string(path) {
                local.extend(lua.lines().filter(|line| line.contains("yamato-")).flat_map(parse_lua_binds));
            }
        }
        let columns = active_columns(&reply, &local);
        if !columns.is_empty() { return columns; }
    }
    let mut columns = Vec::new();
    if config.join("hyprland.lua").is_file() {
        add_column(&mut columns, "Yamato", local_lua_binds());
        if let Ok(text) = std::fs::read_to_string(config.join("hyprland.lua")) {
            add_column(&mut columns, "Hyprland", parse_lua_binds(&text));
        }
    } else {
        for file in ["hyprland/keybinds.conf", "custom/keybinds.conf"] {
            if let Ok(text) = std::fs::read_to_string(config.join(file)) {
                columns.extend(parse(&text).children);
            }
        }
    }
    columns
}

fn niri_columns(text: &str) -> Vec<Section> {
    let (mut shell, mut desktop, mut apps) = (Vec::new(), Vec::new(), Vec::new());
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("binds {") { inside = true; continue; }
        if line == "}" { inside = false; }
        if !inside || line.starts_with('/') { continue; }
        let Some((prefix, rest)) = line.split_once("hotkey-overlay-title=") else { continue };
        if !rest.starts_with('"') { continue; }
        let Some(title) = quoted_strings(rest).into_iter().next().filter(|t| !t.is_empty()) else { continue };
        let Some(combo) = prefix.split_whitespace().next() else { continue };
        // The packaged titles are in the catalog; a user's own title shows as written.
        let Some(binding) = lua_combo_to_bind(combo, crate::i18n::tr_ctx("shortcut", &title)) else { continue };
        if line.contains("yamato-") { shell.push(binding); }
        else if line.contains("spawn") { apps.push(binding); }
        else { desktop.push(binding); }
    }
    let mut columns = Vec::new();
    add_column(&mut columns, "Yamato", shell);
    add_column(&mut columns, t!("Windows and workspaces"), desktop);
    add_column(&mut columns, t!("Applications"), apps);
    columns
}

fn add_column(columns: &mut Vec<Section>, name: &str, binds: Vec<Bind>) {
    if binds.is_empty() { return; }
    let section = Section { name: name.to_owned(), binds, children: vec![] };
    columns.push(Section { children: vec![section], ..Section::default() });
}

fn active_columns(reply: &str, local: &[Bind]) -> Vec<Section> {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Shortcut {
        modmask: u32,
        key: String,
        description: String,
        submap: String,
        arg: String,
    }
    let Ok(bindings) = serde_json::from_str::<Vec<Shortcut>>(reply) else { return vec![] };
    let mut desktop = Vec::new();
    let mut shell = Vec::new();
    for b in bindings {
        if b.description.trim().is_empty() || b.key.is_empty() || !matches!(b.submap.as_str(), "" | "global") {
            continue;
        }
        let mods: Vec<String> = [(64, "Super"), (4, "Ctrl"), (8, "Alt"), (1, "Shift"), (128, "Mod5")]
            .into_iter()
            .filter(|(bit, _)| b.modmask & bit != 0)
            .map(|(_, name)| name.to_owned())
            .collect();
        // Lua dispatchers expose an opaque numeric ID in arg. Use the
        // documented local chord only to group bindings present in j/binds.
        let ours = b.arg.contains("yamato") || local.iter().any(|reference| {
            reference.key.eq_ignore_ascii_case(&b.key) && reference.comment == b.description
                && reference.mods.len() == mods.len() && reference.mods.iter().all(|m| mods.contains(m))
        });
        let column = if ours { &mut shell } else { &mut desktop };
        column.push(Bind { mods, key: b.key, comment: b.description });
    }
    let mut columns = vec![];
    add_column(&mut columns, "Yamato", shell);
    add_column(&mut columns, "Hyprland", desktop);
    columns
}

#[cfg(test)]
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
                                || format!("{} {}", b.mods.join(" "), b.key).to_lowercase().contains(query)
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

struct KeybindRow {
    cap: gtk::Label,
    comment: gtk::Label,
    haystack: String,
}

struct KeybindSection {
    block: gtk::Box,
    name_lower: String,
    rows: Vec<KeybindRow>,
}

struct KeybindColumn {
    container: gtk::Box,
    sections: Vec<KeybindSection>,
}

struct KeybindIndex {
    empty: gtk::Label,
    columns: Vec<KeybindColumn>,
}

impl KeybindIndex {
    fn apply_filter(&self, query: &str) {
        let mut any_col = false;
        for col in &self.columns {
            let mut any_sec = false;
            for sec in &col.sections {
                let sec_match = query.is_empty() || sec.name_lower.contains(query);
                let mut any_row = false;
                for row in &sec.rows {
                    let vis = sec_match || row.haystack.contains(query);
                    row.cap.set_visible(vis);
                    row.comment.set_visible(vis);
                    any_row |= vis;
                }
                sec.block.set_visible(any_row);
                any_sec |= any_row;
            }
            col.container.set_visible(any_sec);
            any_col |= any_sec;
        }
        self.empty.set_visible(!any_col);
    }
}

/// ii's CheatsheetKeybinds: a row of columns, each a column of the sections under
/// a `#!` heading; binds outside such a heading are not shown, as in ii.
fn keybind_columns(columns: &[Section]) -> (gtk::Box, KeybindIndex) {
    let row = gtk::Box::builder().spacing(20).css_classes(["keys-binds"]).build();
    let empty = gtk::Label::builder()
        .label(t!("No shortcuts found"))
        .css_classes(["dim"])
        .visible(columns.is_empty())
        .build();
    row.append(&empty);
    let mut col_idx = Vec::with_capacity(columns.len());
    for column in columns {
        let sections = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(20).build();
        let mut sec_idx = Vec::with_capacity(column.children.len());
        for section in &column.children {
            let block = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(7).build();
            block.append(&gtk::Label::builder().label(&section.name).xalign(0.0).css_classes(["keys-title"]).build());
            let grid = gtk::Grid::builder().row_spacing(4).column_spacing(4).build();
            let mut rows = Vec::with_capacity(section.binds.len());
            for (i, bind) in section.binds.iter().enumerate() {
                let text = chord(bind);
                let haystack = format!(
                    "{}\0{}\0{} {}",
                    bind.comment.to_lowercase(),
                    text.to_lowercase(),
                    bind.mods.join(" ").to_lowercase(),
                    bind.key.to_lowercase(),
                );
                let cap = gtk::Label::builder()
                    .label(&text)
                    .halign(gtk::Align::Start)
                    .valign(gtk::Align::Center)
                    .css_classes(["keys-cap"])
                    .build();
                grid.attach(&cap, 0, i as i32, 1, 1);
                let comment = gtk::Label::builder().label(&bind.comment).xalign(0.0)
                    .single_line_mode(true).max_width_chars(35).ellipsize(gtk::pango::EllipsizeMode::End)
                    .tooltip_text(&bind.comment)
                    .css_classes(["keys-comment"]).build();
                grid.attach(&comment, 1, i as i32, 1, 1);
                rows.push(KeybindRow { cap, comment, haystack });
            }
            block.append(&grid);
            sections.append(&block);
            sec_idx.push(KeybindSection { block, name_lower: section.name.to_lowercase(), rows });
        }
        row.append(&sections);
        col_idx.push(KeybindColumn { container: sections, sections: sec_idx });
    }
    (row, KeybindIndex { empty, columns: col_idx })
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
        // Table rows in yamato.lua: `{ "SUPER + D", "cmd", "Description" },`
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
    fn live_bindings_skip_hidden_and_nondefault_submaps() {
        let columns = active_columns(r#"[
            {"key":"D","modmask":65,"description":"Open","arg":"yamato-msg open overview"},
            {"key":"Q","modmask":64,"description":"Close","submap":"vm"},
            {"key":"H","modmask":64},
            {"key":"Period","modmask":12,"description":"Test"}
        ]"#, &[]);
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].children[0].binds[0].mods, ["Super", "Shift"]);
        assert_eq!(columns[1].children[0].binds.len(), 1);
        assert_eq!(filter_columns(&columns, "super shift d").len(), 1);
        assert_eq!(filter_columns(&columns, "test").len(), 1);
    }

    #[test]
    fn global_shortcuts_are_visible_but_vm_shortcuts_are_not() {
        let lua = r#"hl.bind("ALT + SUPER + W", hl.dsp.exec_cmd("yamato-msg toggle styles"), { description = "Темы" })"#;
        let cols = active_columns(r#"[
            {"key":"W","modmask":72,"description":"Темы","arg":"649","submap":"global"},
            {"key":"W","modmask":72,"description":"Гостевая ОС","submap":"virtual-machine"}
        ]"#, &parse_lua_binds(lua));
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].children[0].name, "Yamato");
        assert_eq!(cols[0].children[0].binds.len(), 1);
        assert_eq!(cols[0].children[0].binds[0].comment, "Темы");
    }

    #[test]
    fn niri_shortcuts_show_labels_but_not_spawn_arguments_or_hidden_bindings() {
        let columns = niri_columns(r#"binds {
            Super+D repeat=false hotkey-overlay-title="Приложения" { spawn "yamato-msg" "toggle" "overview"; }
            Super+F hotkey-overlay-title=null { fullscreen-window; }
            // Super+S hotkey-overlay-title="Пропуск" { spawn "shortcut"; }
        }"#);
        assert_eq!(columns.len(), 1);
        let keys = &columns[0].children[0].binds;
        assert_eq!(keys.len(), 1);
        assert_eq!(chord(&keys[0]), "Super D");
        assert_eq!(keys[0].comment, "Приложения");
        let packaged = niri_columns(concat!(
            include_str!("../../../session/niri/config.kdl"),
            "\n",
            include_str!("../../../session/niri/yamato.kdl")
        ));
        assert!(packaged.iter().flat_map(|col| &col.children).map(|section| section.binds.len()).sum::<usize>() >= 30);
    }

    #[test]
    fn numeric_lua_dispatchers_are_classified_by_live_chord() {
        let local = parse_lua_binds(r#"{ "CTRL + SUPER + T", "yamato-msg toggle wallpaper", "Wallpaper" }"#);
        let columns = active_columns(r#"[{"key":"T","modmask":68,"description":"Wallpaper","arg":"402"}]"#, &local);
        assert_eq!(columns[0].children[0].name, "Yamato");
    }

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
