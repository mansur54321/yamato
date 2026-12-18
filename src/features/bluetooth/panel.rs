//! The "bluetooth" panel: the adapter switch, known devices (click connects or
//! disconnects, the bin forgets) and, while the panel is open, a scan whose named
//! finds pair on click.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk::{glib, pango, prelude::*};

use super::{device_glyph, Bluetooth, Device, State};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

/// Height of a device list before it scrolls (about six rows).
const LIST_MAX_HEIGHT: i32 = 300;

struct View {
    root: gtk::Box,
    subtitle: gtk::Label,
    power: gtk::Switch,
    prompt_box: gtk::Box,
    prompt_title: gtk::Label,
    prompt_code: gtk::Label,
    prompt_entry: gtk::Entry,
    prompt_confirm: gtk::Button,
    prompt_actions: gtk::Box,
    known_section: gtk::Box,
    known: gtk::Box,
    nearby_section: gtk::Box,
    nearby_title: gtk::Label,
    nearby: gtk::Box,
    note: gtk::Label,
    bt: Option<Rc<Bluetooth>>,
    open: Cell<bool>,
    scan_asked: Cell<bool>,
    /// Devices with a call in flight: shown as busy and not clickable.
    busy: RefCell<HashSet<String>>,
    /// Device armed for two-click Forget confirmation.
    armed_forget: RefCell<Option<String>>,
    /// What the lists were last built from; RSSI-only changes do not rebuild them.
    shown: RefCell<Option<String>>,
}

pub fn build(shell: &Shell) -> Panel {
    let view = Rc::new(View::new(shell.get::<Bluetooth>()));
    let panel = Panel::new(shell, "bluetooth", Placement::TopRight, Reveal::Down, &view.root);

    let opened = view.clone();
    panel.connect_opened(move || {
        opened.open.set(true);
        if let Some(bt) = &opened.bt {
            bt.set_panel_open(true);
        }
        opened.armed_forget.replace(None);
        opened.note.set_visible(false);
        opened.shown.replace(None);
        opened.render();
        opened.power.grab_focus();
    });
    let closed = view.clone();
    panel.connect_closed(move || {
        closed.open.set(false);
        closed.armed_forget.replace(None);
        if let Some(bt) = &closed.bt {
            bt.set_panel_open(false);
            if closed.scan_asked.replace(false) {
                bt.scan(false);
            }
        }
    });
    let hidden = view.clone();
    panel.connect_hidden(move || {
        clear(&hidden.known);
        clear(&hidden.nearby);
        hidden.shown.replace(None);
        util::trim_heap();
    });
    if let Some(bt) = &view.bt {
        let weak = Rc::downgrade(&view);
        bt.subscribe(move |_| {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if view.open.get() {
                view.render();
            }
            glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(&view);
        bt.subscribe_prompt(move |_| {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            view.render_prompt();
            glib::ControlFlow::Continue
        });
    }
    let switched = Rc::downgrade(&view);
    view.power.connect_state_set(move |_, on| {
        let Some(view) = switched.upgrade() else { return glib::Propagation::Proceed };
        let Some(bt) = view.bt.clone() else { return glib::Propagation::Stop };
        if bt.state().powered != on {
            let weak = Rc::downgrade(&view);
            bt.set_powered(on, move |r| {
                if let (Some(view), Err(e)) = (weak.upgrade(), r) {
                    view.show_note(&t!("Power · {}", e));
                    if view.open.get() {
                        view.render();
                    }
                }
            });
        }
        glib::Propagation::Proceed
    });
    panel
}

impl View {
    fn new(bt: Option<Rc<Bluetooth>>) -> Self {
        let glyph = crate::util::icon("bluetooth");
        glyph.add_css_class("bt-head-glyph");
        glyph.set_valign(gtk::Align::Center);
        let title = label("Bluetooth", &["panel-title"]);
        let subtitle = label("", &["dim"]);
        let names = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        names.append(&title);
        names.append(&subtitle);
        let power = gtk::Switch::builder().valign(gtk::Align::Center).build();
        power.set_tooltip_text(Some(t!("Adapter power")));
        let head = gtk::Box::builder().css_classes(["bt-head"]).build();
        head.append(&glyph);
        head.append(&names);
        head.append(&power);

        let prompt_title = label("", &["bt-prompt-title"]);
        prompt_title.set_wrap(true);
        let prompt_code = label("", &["bt-prompt-code", "mono", "accent"]);
        let prompt_entry = gtk::Entry::builder().css_classes(["net-dns-entry", "bt-prompt-entry", "mono"]).visible(false).build();
        let confirm = gtk::Button::builder().label(t!("Confirm")).css_classes(["chip", "bt-confirm"]).build();
        let reject = gtk::Button::builder().label(t!("Reject")).css_classes(["chip", "bt-reject"]).build();
        util::set_pointer(&confirm);
        util::set_pointer(&reject);
        if let Some(bt_c) = bt.clone() {
            let entry = prompt_entry.clone();
            confirm.connect_clicked(move |_| {
                if bt_c.respond_prompt(true, &entry.text()) {
                    entry.set_text("");
                }
            });
        }
        if let Some(bt_r) = bt.clone() {
            let entry = prompt_entry.clone();
            reject.connect_clicked(move |_| {
                bt_r.respond_prompt(false, "");
                entry.set_text("");
            });
        }
        // Confirm only once what is typed is a valid answer; Enter confirms.
        if let Some(bt_v) = bt.clone() {
            let c = confirm.clone();
            prompt_entry.connect_changed(move |entry| {
                let input = bt_v.prompt().and_then(|p| p.input);
                c.set_sensitive(input.is_none_or(|i| i.reply(&entry.text()).is_some()));
            });
        }
        let c = confirm.clone();
        prompt_entry.connect_activate(move |_| {
            if c.is_sensitive() {
                c.emit_clicked();
            }
        });
        let prompt_actions = gtk::Box::builder().css_classes(["bt-prompt-actions"]).build();
        prompt_actions.append(&confirm);
        prompt_actions.append(&reject);
        let prompt_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["bt-prompt"])
            .visible(false)
            .build();
        prompt_box.append(&prompt_title);
        prompt_box.append(&prompt_code);
        prompt_box.append(&prompt_entry);
        prompt_box.append(&prompt_actions);

        let known = list();
        let known_section = section(&label(t!("My devices"), &["section-title"]), &scrolled(&known));
        let nearby = list();
        let nearby_title = label("", &["section-title"]);
        let nearby_section = section(&nearby_title, &scrolled(&nearby));

        let note = label("", &["bt-note"]);
        note.set_wrap(true);
        note.set_max_width_chars(40);
        note.set_visible(false);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["bt-panel"])
            .build();
        root.append(&head);
        root.append(&prompt_box);
        root.append(&known_section);
        root.append(&nearby_section);
        root.append(&note);
        Self {
            root,
            subtitle,
            power,
            prompt_box,
            prompt_title,
            prompt_code,
            prompt_entry,
            prompt_confirm: confirm,
            prompt_actions,
            known_section,
            known,
            nearby_section,
            nearby_title,
            nearby,
            note,
            bt,
            open: Cell::new(false),
            scan_asked: Cell::new(false),
            busy: RefCell::default(),
            armed_forget: RefCell::default(),
            shown: RefCell::new(None),
        }
    }

    fn render_prompt(&self) {
        let Some(bt) = &self.bt else { return };
        let Some(p) = bt.prompt() else {
            self.prompt_box.set_visible(false);
            return;
        };
        let state = bt.state();
        let dev = state
            .devices
            .iter()
            .find(|d| d.path == p.device_path)
            .map(|d| d.name.as_str())
            .unwrap_or(t!("Bluetooth device"));
        self.prompt_title.set_label(&format!("{dev}: {}", p.message));
        match &p.code {
            Some(c) => {
                self.prompt_code.set_label(c);
                self.prompt_code.set_visible(true);
            }
            None => self.prompt_code.set_visible(false),
        }
        self.prompt_actions.set_visible(p.interactive);
        let typing = p.input.is_some();
        if typing && !WidgetExt::is_visible(&self.prompt_entry) {
            self.prompt_entry.set_text("");
            self.prompt_entry.set_placeholder_text(Some(match p.input {
                Some(crate::features::bluetooth::Input::Passkey) => "6 digits",
                _ => "PIN",
            }));
            let entry = self.prompt_entry.clone();
            glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        }
        self.prompt_entry.set_visible(typing);
        self.prompt_confirm.set_sensitive(p.input.is_none_or(|i| i.reply(&self.prompt_entry.text()).is_some()));
        self.prompt_box.set_visible(true);
    }

    fn render(self: &Rc<Self>) {
        self.render_prompt();
        let state = self.bt.as_ref().map(|b| b.state()).unwrap_or_default();
        self.power.set_sensitive(state.available);
        if self.power.is_active() != state.powered {
            // Only follow BlueZ here; the handler sees powered == on and does nothing.
            self.power.set_state(state.powered);
            self.power.set_active(state.powered);
        }
        self.subtitle.set_label(&subtitle(&state));

        // The scan runs ONLY while the panel is open and the adapter is on.
        if let Some(bt) = &self.bt {
            if self.open.get() && state.powered && !self.scan_asked.get() {
                self.scan_asked.set(true);
                bt.scan(true);
            } else if (!self.open.get() || !state.powered) && self.scan_asked.replace(false) {
                bt.scan(false);
            }
        }

        let key = self.key(&state);
        if self.shown.borrow().as_deref() == Some(key.as_str()) {
            return;
        }
        self.shown.replace(Some(key));

        let (known, nearby): (Vec<_>, Vec<_>) =
            state.devices.iter().filter(|d| d.paired || d.named).partition(|d| d.paired);
        clear(&self.known);
        clear(&self.nearby);
        for d in &known {
            self.known.append(&self.row(d));
        }
        for d in &nearby {
            self.nearby.append(&self.row(d));
        }
        self.known_section.set_visible(state.powered && !known.is_empty());
        self.nearby_section.set_visible(state.powered);
        self.nearby_title.set_label(if state.discovering {
            t!("Searching nearby…")
        } else {
            t!("Nearby")
        });
        if state.powered && nearby.is_empty() {
            if state.discovering {
                self.nearby.append(&crate::util::spinner());
            } else {
                self.nearby.append(&label(t!("No devices nearby"), &["dim", "bt-empty"]));
            }
        }
    }

    /// Everything a row shows, so a burst of RSSI updates does not rebuild the lists.
    fn key(&self, state: &State) -> String {
        let busy = self.busy.borrow();
        let armed = self.armed_forget.borrow();
        let mut key = format!("{}{}{}|{:?}", state.available, state.powered, state.discovering, armed.as_deref());
        for d in &state.devices {
            key.push_str(&format!(
                "|{}{}{}{}{}{:?}{}",
                d.path,
                d.name,
                d.icon,
                d.paired,
                d.connected,
                d.battery,
                busy.contains(&d.path)
            ));
        }
        key
    }

    fn row(self: &Rc<Self>, device: &Device) -> gtk::Box {
        let busy = self.busy.borrow().contains(&device.path);
        let name = label(&device.name, &["bt-name"]);
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_max_width_chars(26);
        let detail = label(&detail(device, busy), &["dim", "bt-detail"]);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        text.append(&name);
        text.append(&detail);
        let inner = gtk::Box::builder().css_classes(["bt-device"]).build();
        if busy {
            inner.append(&crate::util::spinner());
        } else {
            inner.append(&label(device_glyph(&device.icon), &["icon", "bt-device-glyph"]));
        }
        inner.append(&text);

        let main = gtk::Button::builder()
            .child(&inner)
            .css_classes(["bt-row-main"])
            .focus_on_click(false)
            .hexpand(true)
            .sensitive(!busy)
            .build();
        main.set_tooltip_text(Some(if device.connected {
            t!("Disconnect")
        } else if device.paired {
            t!("Connect")
        } else {
            t!("Pair and connect")
        }));
        if device.connected {
            main.add_css_class("on");
        }
        let (weak, d) = (Rc::downgrade(self), device.clone());
        main.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.act(&d);
            }
        });

        let row = gtk::Box::builder().css_classes(["bt-row"]).build();
        row.append(&main);
        if device.paired {
            let armed = self.armed_forget.borrow().as_deref() == Some(device.path.as_str());
            let forget = gtk::Button::builder()
                .child(&util::icon(if armed { "delete_forever" } else { "delete" }))
                .css_classes(if armed { vec!["icon-button", "bt-forget", "urgent"] } else { vec!["icon-button", "bt-forget"] })
                .focus_on_click(false)
                .valign(gtk::Align::Center)
                .sensitive(!busy)
                .tooltip_text(if armed { t!("Click again to forget") } else { t!("Forget") })
                .build();
            let (weak, d) = (Rc::downgrade(self), device.clone());
            forget.connect_clicked(move |_| {
                let Some(view) = weak.upgrade() else { return };
                if view.armed_forget.borrow().as_deref() == Some(d.path.as_str()) {
                    view.armed_forget.replace(None);
                    view.run(&d, |bt, d, done| bt.forget(d, done), t!("Forget"));
                } else {
                    let path = d.path.clone();
                    view.armed_forget.replace(Some(path.clone()));
                    view.show_note(&t!("Click the trash can again to forget {}", d.name));
                    view.render();
                    let w = Rc::downgrade(&view);
                    glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
                        if let Some(view) = w.upgrade()
                            && view.armed_forget.borrow().as_deref() == Some(path.as_str())
                        {
                            view.armed_forget.replace(None);
                            view.note.set_visible(false);
                            if view.open.get() {
                                view.render();
                            }
                        }
                    });
                }
            });
            row.append(&forget);
        }
        row
    }

    fn act(self: &Rc<Self>, device: &Device) {
        if device.connected {
            self.run(device, |bt, d, done| bt.disconnect(d, done), t!("Disconnect"));
        } else if device.paired {
            self.run(device, |bt, d, done| bt.connect(d, done), t!("Connect"));
        } else {
            self.run(device, |bt, d, done| bt.pair(d, done), t!("Pair"));
        }
    }

    /// One call for one device: busy while it runs, an error in the note after.
    fn run(
        self: &Rc<Self>,
        device: &Device,
        call: impl FnOnce(&Rc<Bluetooth>, &Device, Box<dyn FnOnce(Result<(), String>)>),
        what: &'static str,
    ) {
        let Some(bt) = self.bt.clone() else { return };
        if !self.busy.borrow_mut().insert(device.path.clone()) {
            return;
        }
        self.note.set_visible(false);
        self.render();
        let (weak, path, name) = (Rc::downgrade(self), device.path.clone(), device.name.clone());
        call(
            &bt,
            device,
            Box::new(move |r| {
                let Some(view) = weak.upgrade() else { return };
                view.busy.borrow_mut().remove(&path);
                if let Err(e) = r {
                    view.show_note(&format!("{what} {name}: {e}"));
                }
                if view.open.get() {
                    view.render();
                }
            }),
        );
    }

    fn show_note(&self, text: &str) {
        self.note.set_label(text);
        self.note.set_visible(true);
    }
}

fn subtitle(state: &State) -> String {
    if !state.available {
        return t!("No adapter found").into();
    }
    if !state.powered {
        return tc!("bluetooth", "Off").into();
    }
    let connected: Vec<_> = state.devices.iter().filter(|d| d.connected).map(|d| d.name.as_str()).collect();
    match connected.as_slice() {
        [] => t!("On · no connections").into(),
        [one] => t!("Connected · {}", one),
        many => t!("Devices connected · {}", many.len()),
    }
}

fn detail(device: &Device, busy: bool) -> String {
    if busy {
        return if device.connected { t!("Disconnecting…") } else if device.paired { t!("Connecting…") } else { t!("Pairing…") }.into();
    }
    let mut parts = vec![if device.connected { t!("Connected") } else if device.paired { t!("Paired") } else { t!("Not paired") }.to_owned()];
    if let Some(b) = device.battery {
        parts.push(format!("{b}%"));
    }
    parts.join(" · ")
}

fn list() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["bt-list"])
        .build()
}

fn scrolled(child: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(LIST_MAX_HEIGHT)
        .build()
}

fn section(title: &gtk::Label, body: &impl IsA<gtk::Widget>) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section"])
        .build();
    section.append(title);
    section.append(body);
    section
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(if classes.contains(&"icon") { 0.5 } else { 0. }).css_classes(classes).build()
}

fn clear(list: &gtk::Box) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}
