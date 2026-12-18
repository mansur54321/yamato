//! Running windows and frequently used applications share the same keyboard
//! selection. Window ids are re-read whenever the launcher opens.

use super::*;

const COLUMNS: usize = 2;
const LIMIT: usize = 14;

fn reveal(button: &gtk::Button) {
    let Some(view) = button.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() else { return };
    let Some(group) = view.child() else { return };
    if let Some(r) = button.compute_bounds(&group)
        && let Some(adj) = view.vadjustment()
    {
        adj.clamp_page(r.y() as f64, (r.y() + r.height()) as f64);
    }
}

pub(super) fn enabled(shell: &Shell) -> bool {
    shell.style().meta().layout() != crate::style::Layout::Ii
}

pub(super) struct Launcher {
    pub root: gtk::Box,
    windows: gtk::Box,
    grid: gtk::Grid,
    scroll: gtk::ScrolledWindow,
    groups: RefCell<Vec<(gtk::Button, gtk::Label)>>,
    category: Cell<usize>,
    index: Cell<Option<usize>>,
    entries: RefCell<Vec<(gtk::Button, Run)>>,
    running: RefCell<Vec<(gtk::Button, Run)>>,
}

impl Launcher {
    pub fn new() -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["apps-home"])
            .spacing(11)
            .visible(false)
            .build();
        let grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .row_homogeneous(true)
            .valign(gtk::Align::Start)
            .column_spacing(4)
            .row_spacing(2)
            .build();
        let windows = gtk::Box::builder().spacing(8).homogeneous(true).css_classes(["app-windows"]).build();
        let scroll = gtk::ScrolledWindow::builder().child(&grid).hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never).css_classes(["app-list"]).build();
        Self { root, grid, scroll, groups: RefCell::default(), category: Cell::new(1), windows, index: Cell::new(None), entries: RefCell::default(), running: RefCell::default() }
    }

    pub fn wire(&self, state: &Rc<State>) {
        self.root.append(&self.windows);
        let body = gtk::Box::builder().css_classes(["apps-browser"]).spacing(12).build();
        let groups = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(1).build();
        for (i, (name, icon, _)) in search::GROUPS.iter().enumerate() {
            let name = crate::i18n::tr(name);
            let line = gtk::Box::builder().spacing(9).build();
            line.append(&util::icon(icon));
            let title = gtk::Label::builder().label(name).hexpand(true).xalign(0.).build();
            line.append(&title);
            let count = gtk::Label::builder().css_classes(["category-count"]).build();
            line.append(&count);
            let b = gtk::Button::builder().child(&line).focusable(false).css_classes(["apps-category"]).build();
            b.update_property(&[gtk::accessible::Property::Label(name)]);
            b.set_tooltip_text(Some(&format!("{name} · Page Up / Page Down")));
            util::set_pointer(&b);
            let weak = Rc::downgrade(state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.launcher.filter(&s, i);
                    s.entry.grab_focus();
                }
            });
            groups.append(&b);
            self.groups.borrow_mut().push((b, count));
        }
        let nav = gtk::ScrolledWindow::builder().child(&groups).hexpand(false).css_classes(["apps-categories"])
            .hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).build();
        body.append(&nav);
        body.append(&self.scroll);
        self.root.append(&body);
        let modes = gtk::Box::builder().homogeneous(true).spacing(3).css_classes(["apps-modes"]).build();
        for (icon, name, prefix) in [
            ("grid_view", t!("Desktops"), ""),
            ("web_asset", t!("All windows"), search::WINDOW),
            ("content_paste", t!("Clipboard"), search::CLIPBOARD),
            ("mood", t!("Emoji"), search::EMOJIS),
        ] {
            let row = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
            row.append(&util::icon(icon));
            row.append(&gtk::Label::new(Some(name)));
            let b = gtk::Button::builder().child(&row).css_classes(["apps-mode"]).focusable(false).build();
            util::set_pointer(&b);
            let weak = Rc::downgrade(state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    if prefix.is_empty() {
                        s.desktops.set(true);
                        s.changed();
                    } else {
                        s.preset(prefix, true);
                    }
                }
            });
            modes.append(&b);
        }
        self.root.append(&modes);
    }

    pub fn clear(&self) {
        self.index.set(None);
        self.entries.borrow_mut().clear();
        self.running.borrow_mut().clear();
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        while let Some(child) = self.windows.first_child() {
            self.windows.remove(&child);
        }
    }

    pub fn populate(&self, state: &Rc<State>) {
        self.index.set(None);
        self.root.remove_css_class("show-shortcuts");
        self.refresh_windows(state);
        let history = state.frecency.borrow();
        let mut counts = vec![0; search::GROUPS.len()];
        for app in state.apps.borrow().iter() {
            counts[0] += usize::from(history.get(&app.id).is_some_and(|n| *n > 0));
            counts[1] += 1;
            counts[app.category] += 1;
        }
        drop(history);
        counts[0] = counts[0].min(LIMIT);
        for (i, (button, label)) in self.groups.borrow().iter().enumerate() {
            button.set_visible(i == 1 || counts[i] > 0);
            label.set_label(&counts[i].to_string());
        }
        let height = state.shell.focused_monitor().map_or(1080, |m| m.geometry().height());
        let width = state.shell.focused_monitor().map_or(1920, |m| m.geometry().width());
        self.root.set_width_request((width - 74).clamp(598, 734));
        self.scroll.set_min_content_height((height - 365).clamp(150, 404));
        self.filter(state, usize::from(counts[0] == 0));
    }

    fn filter(&self, state: &Rc<State>, category: usize) {
        self.index.set(None);
        let previous = self.category.replace(category);
        self.scroll.vadjustment().set_value(0.);
        for (i, (button, _)) in self.groups.borrow().iter().enumerate() {
            crate::features::power::set_class(button, "current", i == category);
            if i == category { reveal(button); }
        }
        for (button, _) in self.running.borrow().iter() { button.remove_css_class("picked"); }
        let history = state.frecency.borrow();
        let apps = state.apps.borrow();
        let mut list: Vec<_> = apps.iter().filter(|app| match category {
            0 => history.get(&app.id).is_some_and(|v| *v > 0),
            1 => true,
            _ => app.category == category,
        }).collect();
        if category == 0 {
            list.sort_by_cached_key(|a| (std::cmp::Reverse(history[&a.id]), a.name.to_lowercase()));
            list.truncate(LIMIT);
        } else {
            list.sort_by_cached_key(|a| a.name.to_lowercase());
        }
        let mut entries = self.entries.borrow_mut();
        if previous == category && entries.len() == list.len()
            && entries
                .iter()
                .zip(&list)
                .all(|((_, run), a)| matches!(run, Run::App(info, id, _) if *id == a.id && info == &a.info))
        {
            for (button, _) in entries.iter() {
                button.remove_css_class("picked");
            }
            return;
        }
        entries.clear();
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        for (i, app) in list.into_iter().enumerate() {
            let item = search::app_item(app);
            let image = gtk::Image::builder().pixel_size(34).icon_name("application-x-executable").build();
            if let Icon::System(icon) = &item.icon {
                match state.app_icon(icon) {
                    Some(paintable) => image.set_paintable(Some(&paintable)),
                    None => image.set_from_gicon(icon),
                }
            }
            let title = gtk::Label::builder()
                .label(&app.name)
                .max_width_chars(1)
                .hexpand(true)
                .xalign(0.)
                .single_line_mode(true)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            let body = gtk::Box::builder().spacing(12).build();
            let art = gtk::Overlay::builder().child(&image).valign(gtk::Align::Center).build();
            body.append(&art);
            let labels = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2)
                .hexpand(true).valign(gtk::Align::Center).build();
            labels.append(&title);
            if category < 2 {
                labels.append(&gtk::Label::builder().label(crate::i18n::tr(search::GROUPS[app.category].0))
                    .css_classes(["app-kind"]).xalign(0.).build());
            }
            body.append(&labels);
            let hint = gtk::Label::builder()
                .label((i + 1).to_string())
                .css_classes(["apps-index"])
                .valign(gtk::Align::Center)
                .build();
            if i < 9 {
                hint.set_halign(gtk::Align::Center);
                hint.set_can_target(false);
                art.add_overlay(&hint);
            }
            let b = gtk::Button::builder()
                .child(&body)
                .css_classes(["app-launch"])
                .hexpand(true)
                .focusable(false)
                .tooltip_text(if i < 9 { format!("{} · Ctrl+{}", app.name, i + 1) } else { app.name.clone() })
                .build();
            util::set_pointer(&b);
            if !item.actions.is_empty() {
                let actions = item.actions;
                let menu = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
                let weak = Rc::downgrade(state);
                menu.connect_released(move |gesture, _, _, _| {
                    if let Some(b) = gesture.widget().and_downcast::<gtk::Button>()
                        && let Some(s) = weak.upgrade() { s.application_menu(&b, &actions); }
                });
                b.add_controller(menu);
            }
            let weak = Rc::downgrade(state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.launcher.launch(&s, i);
                }
            });
            self.grid.attach(&b, (i % COLUMNS) as i32, (i / COLUMNS) as i32, 1, 1);
            entries.push((b, item.run));
        }
    }

    fn refresh_windows(&self, state: &Rc<State>) {
        let mut running = self.running.borrow_mut();
        running.clear();
        while let Some(child) = self.windows.first_child() {
            self.windows.remove(&child);
        }
        let mut windows = state.open_windows();
        let wm = state.shell.niri().state();
        windows.sort_by_key(|w| !wm.windows.windows.get(&w.id).is_some_and(|p| p.is_focused));
        self.windows.set_visible(!windows.is_empty());
        for w in windows.into_iter().take(2) {
            let row = gtk::Box::builder().spacing(11).build();
            let icon = w.icon.unwrap_or_else(|| crate::features::ii_bar::app_icon(&w.app_id));
            row.append(&gtk::Image::builder().gicon(&icon).pixel_size(29).build());
            let caption = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
            let place =
                if w.workspace.is_empty() { tc!("state", "Open").to_owned() } else { t!("Desktop {}", w.workspace) };
            caption.append(&gtk::Label::builder().label(place).xalign(0.).css_classes(["app-workspace"]).build());
            caption.append(
                &gtk::Label::builder()
                    .label(&w.title)
                    .xalign(0.)
                    .max_width_chars(1)
                    .single_line_mode(true)
                    .ellipsize(pango::EllipsizeMode::End)
                    .build(),
            );
            row.append(&caption);
            row.append(&util::icon("north_east"));
            let b = gtk::Button::builder()
                .child(&row)
                .tooltip_text(&w.title)
                .css_classes(["app-switch"])
                .hexpand(true)
                .focusable(false)
                .build();
            util::set_pointer(&b);
            let weak = Rc::downgrade(state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.execute(&Run::FocusWindow(w.id));
                }
            });
            self.windows.append(&b);
            running.push((b, Run::FocusWindow(w.id)));
        }
    }

    pub fn launch(&self, state: &Rc<State>, at: usize) {
        let run = self.entries.borrow().iter().chain(self.running.borrow().iter()).nth(at).map(|(_, run)| run.clone());
        if let Some(run) = run {
            state.execute(&run);
        }
    }

    pub fn key(&self, state: &Rc<State>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if matches!(key, gdk::Key::Page_Down | gdk::Key::Page_Up) {
            let step = if key == gdk::Key::Page_Down { 1 } else { -1 };
            let next = {
                let groups = self.groups.borrow();
                (1..=groups.len() as i32)
                    .map(|i| (self.category.get() as i32 + i * step).rem_euclid(groups.len() as i32) as usize)
                    .find(|&i| groups[i].0.is_visible())
            };
            if let Some(next) = next { self.filter(state, next); }
            return true;
        }
        let apps = self.entries.borrow().len();
        let n = apps + self.running.borrow().len();
        if n == 0 {
            return false;
        }
        if mods.contains(gdk::ModifierType::CONTROL_MASK)
            && let Some(digit) = key.to_unicode().and_then(|c| c.to_digit(10))
            && (1..=apps).contains(&(digit as usize))
        {
            self.launch(state, digit as usize - 1);
            return true;
        }
        let delta = match key {
            gdk::Key::Control_L | gdk::Key::Control_R => {
                self.root.add_css_class("show-shortcuts");
                return false;
            }
            gdk::Key::Right | gdk::Key::KP_Right | gdk::Key::Tab => 1,
            gdk::Key::Left | gdk::Key::KP_Left | gdk::Key::ISO_Left_Tab => -1,
            gdk::Key::Down | gdk::Key::KP_Down => COLUMNS as i32,
            gdk::Key::Up | gdk::Key::KP_Up => -(COLUMNS as i32),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                if let Some(i) = self.index.get() {
                    self.launch(state, i);
                }
                return true;
            }
            _ => return false,
        };
        let at = match self.index.get() {
            Some(i) => (i as i32 + delta).rem_euclid(n as i32) as usize,
            None if delta < 0 => n - 1,
            None => 0,
        };
        self.index.set(Some(at));
        for (i, (b, _)) in self.entries.borrow().iter().chain(self.running.borrow().iter()).enumerate() {
            crate::features::power::set_class(b, "picked", i == at);
            if i == at { reveal(b); }
        }
        true
    }
}
