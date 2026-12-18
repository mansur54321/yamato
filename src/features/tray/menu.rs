//! dbusmenu (com.canonical.dbusmenu) for tray items: the item's layout becomes a
//! `gio::Menu` in a PopoverMenu under its icon, and activations go back as events.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::{gio, glib, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};

use super::item::{Item, TIMEOUT_MS};

const DBUSMENU: &str = "com.canonical.dbusmenu";
const PREFIX: &str = "sni";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Toggle {
    #[default]
    None,
    Check(bool),
    Radio(bool),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Node {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub toggle: Toggle,
    pub icon: String,
    pub submenu: bool,
    pub children: Vec<Node>,
}

/// One item's menu object, shared by the open popover and its actions.
struct Target {
    bus: gio::DBusConnection,
    service: String,
    path: String,
    refreshing: Cell<bool>,
    stale: Cell<bool>,
    /// The layout on screen: apps often re-announce an unchanged menu (on every
    /// AboutToShow, say), and a rebuild would reset the keyboard position.
    shown: RefCell<Option<Node>>,
}

struct Open {
    popover: gtk::PopoverMenu,
    target: Rc<Target>,
    _signals: [gio::SignalSubscription; 2],
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    /// The menu being fetched: more clicks on its item meanwhile change nothing.
    static LOADING: RefCell<Option<Rc<Target>>> = const { RefCell::new(None) };
}

/// Fetches the item's menu and pops it up under `anchor`.
pub fn open(item: &Rc<Item>, menu_path: &str, anchor: &gtk::Widget, context: Option<(i32, i32)>) {
    let loading = LOADING.with(|loading| {
        let loading = loading.borrow();
        loading.as_ref().is_some_and(|t| t.service == item.service && t.path == menu_path)
    });
    if loading {
        return;
    }
    let target = Rc::new(Target {
        bus: item.bus().clone(),
        service: item.service.clone(),
        path: menu_path.to_owned(),
        refreshing: Cell::new(false),
        stale: Cell::new(false),
        shown: RefCell::new(None),
    });
    LOADING.with(|loading| loading.replace(Some(target.clone())));
    // The layout is read once AboutToShow is answered, whatever the answer:
    // libdbusmenu runs the app's handler from an idle, so a GetLayout sent right
    // behind it would read the menu as it was. Refused in the read-only session,
    // it answers at once.
    let anchor = anchor.downgrade();
    let item = Rc::downgrade(item);
    let next = target.clone();
    target.call("AboutToShow", (0i32,).to_variant(), move |_| {
        next.layout(move |target, root| {
            // Dropped if another menu was asked for since.
            let current = LOADING.with(|loading| {
                let mut loading = loading.borrow_mut();
                let current = loading.as_ref().is_some_and(|t| Rc::ptr_eq(t, target));
                if current {
                    loading.take();
                }
                current
            });
            // An item hidden or gone meanwhile would get a popover that waits
            // unmapped, pops up later on, and leaves the bar keeping the keyboard.
            let Some(anchor) = anchor.upgrade().filter(|a| current && a.is_mapped()) else { return };
            if layer_window(&anchor)
                .as_ref()
                .and_then(crate::app::Shell::panel_for_window)
                .is_some_and(|p| !p.is_open())
            {
                return;
            }
            if let Some(root) = root.filter(|r| r.children.iter().any(|c| c.visible && !c.separator)) {
                show(target, root, &anchor);
            } else if let (Some((x, y)), Some(item)) = (context, item.upgrade()) {
                // Some apps keep advertising a menu after unexporting its layout.
                // Request their native menu once. Never turn this into Activate.
                item.context_menu(x, y);
            }
        });
    });
}

pub fn close() {
    LOADING.with(|loading| loading.take());
    let open = OPEN.with(|open| open.borrow_mut().take());
    if let Some(open) = open {
        open.popover.popdown();
    }
}

fn show(target: &Rc<Target>, root: Node, anchor: &gtk::Widget) {
    close();
    let actions = gio::SimpleActionGroup::new();
    let model = build(&root.children, &actions, target);
    if model.n_items() == 0 {
        log::debug!("tray: {}: the menu is empty", target.service);
        return;
    }
    let popover = gtk::PopoverMenu::from_model(Some(&model));
    popover.add_css_class("tray-menu");
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_focusable(true);
    popover.set_has_arrow(false);
    popover.insert_action_group(PREFIX, Some(&actions));
    popover.set_parent(anchor);
    // A Wayland popup takes focus from its parent. Keep the drawer open
    // until the popup unmaps, including during submenu navigation.
    let window = layer_window(anchor);
    let panel = window.as_ref().and_then(crate::app::Shell::panel_for_window);
    if let Some(panel) = &panel {
        panel.hold(true);
    }
    // Only the non-interactive bar needs a temporary keyboard mode.
    let window = window.filter(|w| w.keyboard_mode() == KeyboardMode::None);
    if let Some(window) = &window {
        window.set_keyboard_mode(KeyboardMode::OnDemand);
    }
    // Unmap covers both popdown and removal of the icon or its parent.
    let window = window.map(|window| window.downgrade());
    popover.connect_unmap(move |popover| {
        if let Some(panel) = &panel {
            panel.hold(false);
        }
        if let Some(window) = window.as_ref().and_then(|window| window.upgrade()) {
            window.set_keyboard_mode(KeyboardMode::None);
        }
        OPEN.with(|open| {
            let mut open = open.borrow_mut();
            if open.as_ref().is_some_and(|o| &o.popover == popover) {
                open.take();
            }
        });
        let popover = popover.clone();
        glib::idle_add_local_once(move || {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
    });
    let signals = ["LayoutUpdated", "ItemsPropertiesUpdated"].map(|member| {
        let weak = Rc::downgrade(target);
        target.bus.subscribe_to_signal(
            Some(target.service.as_str()),
            Some(DBUSMENU),
            Some(member),
            Some(target.path.as_str()),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(target) = weak.upgrade() {
                    refresh(&target);
                }
            },
        )
    });
    OPEN.with(|open| {
        open.replace(Some(Open { popover: popover.clone(), target: target.clone(), _signals: signals }));
    });
    target.shown.replace(Some(root));
    navigation(&popover);
    popover.popup();
}

fn navigation(popover: &gtk::PopoverMenu) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|keys, key, _, _| {
        use gtk::gdk::Key;
        let Some(popup) = keys.widget().filter(|w| !w.has_css_class("navigating")) else {
            return glib::Propagation::Proceed;
        };
        // GTK can give the last action (often Quit) focus before any
        // selection. Require explicit navigation before accepting Enter.
        let direction = match key {
            Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space | Key::KP_Space => return glib::Propagation::Stop,
            Key::Down | Key::KP_Down | Key::Tab => gtk::DirectionType::TabForward,
            Key::Up | Key::KP_Up | Key::ISO_Left_Tab => gtk::DirectionType::TabBackward,
            _ => return glib::Propagation::Proceed,
        };
        popup.add_css_class("navigating");
        if let Some(root) = popup.root() {
            root.set_focus(Some(&popup));
        }
        popup.child_focus(direction);
        glib::Propagation::Stop
    });
    popover.add_controller(keys);
    // Wayland can replay the parent surface's last pointer coordinates
    // on the popup at map time and again on each keypress. Ignore that
    // position until the pointer actually moves in the popup.
    let motion = gtk::EventControllerLegacy::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let original = Cell::new(None);
    motion.connect_event(move |ctl, event| {
        if event.event_type() == gtk::gdk::EventType::MotionNotify
            && let Some(popup) = ctl.widget().and_downcast::<gtk::PopoverMenu>()
        {
            if event.surface() != popup.surface() {
                original.set(event.position());
                return glib::Propagation::Stop;
            }
            if original.get() == event.position() {
                return glib::Propagation::Stop;
            }
            original.set(None);
            popup.remove_css_class("resting");
        }
        glib::Propagation::Proceed
    });
    popover.add_controller(motion);
    popover.add_css_class("resting");
}

/// Rebuilds the open menu after the app changed it.
fn refresh(target: &Rc<Target>) {
    if target.refreshing.replace(true) {
        target.stale.set(true);
        return;
    }
    target.layout(|target, root| {
        target.refreshing.set(false);
        if let Some(root) = root {
            let changed = target.shown.borrow().as_ref() != Some(&root);
            if changed {
                update(target, root);
            }
        }
        if target.stale.replace(false) {
            refresh(target);
        }
    });
}

/// A new layout needs a fresh selection, just like opening the menu.
fn update(target: &Rc<Target>, root: Node) {
    let popover = OPEN.with(|open| {
        let open = open.borrow();
        open.as_ref().filter(|o| Rc::ptr_eq(&o.target, target)).map(|o| o.popover.clone())
    });
    let Some(popover) = popover else {
        return;
    };
    let actions = gio::SimpleActionGroup::new();
    let model = build(&root.children, &actions, target);
    if model.n_items() == 0 {
        return close();
    }
    popover.insert_action_group(PREFIX, Some(&actions));
    popover.set_menu_model(Some(&model));
    target.shown.replace(Some(root));
    popover.remove_css_class("navigating");
    popover.add_css_class("resting");
}

fn layer_window(widget: &gtk::Widget) -> Option<gtk::Window> {
    let window = widget.root()?.downcast::<gtk::Window>().ok()?;
    window.is_layer_window().then_some(window)
}

impl Target {
    /// Calls that make the app act; GetLayout, a read, goes straight to the bus.
    fn call(&self, method: &str, args: glib::Variant, done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static) {
        super::act(&self.bus, &self.service, &self.path, DBUSMENU, method, args, done);
    }

    fn layout(self: &Rc<Self>, done: impl FnOnce(&Rc<Self>, Option<Node>) + 'static) {
        let target = self.clone();
        let args = (0i32, -1i32, Vec::<String>::new()).to_variant();
        self.bus.call(
            Some(self.service.as_str()),
            &self.path,
            DBUSMENU,
            "GetLayout",
            Some(&args),
            glib::VariantTy::new("(u(ia{sv}av))").ok(),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |reply| {
                let root = match reply {
                    Ok(reply) => parse_layout(&reply.child_value(1)),
                    Err(e) => {
                        log::warn!("tray: {}: GetLayout: {e}", target.service);
                        None
                    }
                };
                done(&target, root);
            },
        );
    }

    fn clicked(&self, id: i32) {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32);
        let args = (id, "clicked", "".to_variant(), timestamp).to_variant();
        let service = self.service.clone();
        self.call("Event", args, move |reply| {
            if let Err(e) = reply {
                log::debug!("tray: {service}: menu event: {e}");
            }
        });
    }
}

/// Parses a `(ia{sv}av)` layout node and its children.
pub fn parse_layout(value: &glib::Variant) -> Option<Node> {
    if value.type_().as_str() != "(ia{sv}av)" {
        return None;
    }
    let id = value.child_value(0).get::<i32>()?;
    let props: HashMap<String, glib::Variant> = value.child_value(1).get()?;
    let children = value
        .child_value(2)
        .iter()
        .filter_map(|child| child.as_variant())
        .filter_map(|child| parse_layout(&child))
        .collect();
    let text = |key: &str| props.get(key).and_then(|v| v.str()).unwrap_or_default();
    let flag = |key: &str| props.get(key).and_then(|v| v.get::<bool>()).unwrap_or(true);
    let on = props.get("toggle-state").and_then(|v| v.get::<i32>()) == Some(1);
    Some(Node {
        id,
        label: text("label").to_owned(),
        enabled: flag("enabled"),
        visible: flag("visible"),
        separator: text("type") == "separator",
        toggle: match text("toggle-type") {
            "checkmark" => Toggle::Check(on),
            "radio" => Toggle::Radio(on),
            _ => Toggle::None,
        },
        icon: text("icon-name").to_owned(),
        submenu: text("children-display") == "submenu",
        children,
    })
}

/// Separators split the menu into sections; each leaf gets an action `sni.i<id>`.
/// Checks have a boolean state, radios a string state matched against "on".
fn build(nodes: &[Node], actions: &gio::SimpleActionGroup, target: &Rc<Target>) -> gio::Menu {
    let menu = gio::Menu::new();
    let mut section = gio::Menu::new();
    for node in nodes.iter().filter(|n| n.visible) {
        if node.separator {
            if section.n_items() > 0 {
                menu.append_section(None, &section);
                section = gio::Menu::new();
            }
            continue;
        }
        let entry = gio::MenuItem::new(Some(&node.label), None);
        if !node.icon.is_empty() {
            entry.set_icon(&gio::ThemedIcon::new(&node.icon));
        }
        if node.submenu || !node.children.is_empty() {
            entry.set_submenu(Some(&build(&node.children, actions, target)));
            section.append_item(&entry);
            continue;
        }
        let name = format!("i{}", node.id);
        let action = match node.toggle {
            Toggle::None => gio::SimpleAction::new(&name, None),
            Toggle::Check(on) => gio::SimpleAction::new_stateful(&name, None, &on.to_variant()),
            Toggle::Radio(on) => gio::SimpleAction::new_stateful(
                &name,
                Some(glib::VariantTy::STRING),
                &(if on { "on" } else { "off" }).to_variant(),
            ),
        };
        action.set_enabled(node.enabled);
        let (target, id) = (target.clone(), node.id);
        action.connect_activate(move |_, _| target.clicked(id));
        actions.add_action(&action);
        let detailed = format!("{PREFIX}.{name}");
        match node.toggle {
            Toggle::Radio(_) => entry.set_action_and_target_value(Some(&detailed), Some(&"on".to_variant())),
            _ => entry.set_detailed_action(&detailed),
        }
        section.append_item(&entry);
    }
    if section.n_items() > 0 {
        menu.append_section(None, &section);
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i32, props: &[(&str, glib::Variant)], children: Vec<glib::Variant>) -> glib::Variant {
        let props: HashMap<String, glib::Variant> = props.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
        // A Vec<Variant> becomes `av`, each child boxed as on the wire.
        (id, props, children).to_variant()
    }

    #[test]
    fn layout() {
        let check = node(3, &[("label", "_Check".to_variant()), ("toggle-type", "checkmark".to_variant()), ("toggle-state", 1.to_variant())], vec![]);
        let radio = node(5, &[("label", "A".to_variant()), ("toggle-type", "radio".to_variant()), ("toggle-state", 0.to_variant())], vec![]);
        let submenu = node(4, &[("label", "Mode".to_variant()), ("children-display", "submenu".to_variant())], vec![radio]);
        let separator = node(2, &[("type", "separator".to_variant())], vec![]);
        let hidden = node(6, &[("label", "Hidden".to_variant()), ("visible", false.to_variant()), ("enabled", false.to_variant())], vec![]);
        let root = parse_layout(&node(0, &[], vec![check, separator, submenu, hidden])).unwrap();
        assert_eq!(root.children.len(), 4);
        let [check, separator, submenu, hidden] = &root.children[..] else { unreachable!() };
        assert_eq!((check.label.as_str(), check.toggle, check.enabled), ("_Check", Toggle::Check(true), true));
        assert!(separator.separator);
        assert!(submenu.submenu);
        assert_eq!(submenu.children[0].toggle, Toggle::Radio(false));
        assert!(!hidden.visible && !hidden.enabled);
        assert_eq!(parse_layout(&"wrong".to_variant()), None);
    }

    #[test]
    fn unchanged_layout() {
        // What `refresh` compares: an announced menu that looks the same is left
        // open as it is, and one that changed what it shows is rebuilt.
        let menu = |label: &str, state: i32, extra: &[(&str, glib::Variant)]| {
            let mut props = vec![
                ("label", label.to_variant()),
                ("toggle-type", "checkmark".to_variant()),
                ("toggle-state", state.to_variant()),
            ];
            props.extend_from_slice(extra);
            parse_layout(&node(0, &[], vec![node(1, &props, vec![])])).unwrap()
        };
        assert_eq!(menu("Mute", 0, &[]), menu("Mute", 0, &[]));
        assert_eq!(menu("Mute", 0, &[]), menu("Mute", 0, &[("accessible-desc", "Mute".to_variant())]));
        assert_ne!(menu("Mute", 0, &[]), menu("Unmute", 0, &[]));
        assert_ne!(menu("Mute", 0, &[]), menu("Mute", 1, &[]));
    }
}
