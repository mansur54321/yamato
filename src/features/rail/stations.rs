//! Ten workspace stops share one moving GSK marker. The buttons keep their
//! allocations throughout a handover, even when the direction reverses.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use niri_ipc::{Action, WorkspaceReferenceArg};

use super::super::{ii_bar, power::set_class, workspaces::on_scroll_steps};
use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::niri::{self, Backend};
use crate::util;

const COUNT: i32 = 10;

// The bar and the overview share the same ten aliases.
const VOICES: [(&str, &str, &str); COUNT as usize] = [
    ("Miku", "ミク", "Hatsune Miku"),
    ("Rin", "リン", "Kagamine Rin"),
    ("Luka", "ルカ", "Megurine Luka"),
    ("Teto", "テト", "Kasane Teto"),
    ("Len", "レン", "Kagamine Len"),
    ("Gumi", "グミ", "GUMI"),
    ("Neru", "ネル", "Akita Neru"),
    ("Kaito", "カイト", "KAITO"),
    ("Meiko", "メイコ", "MEIKO"),
    ("IA", "イア", "IA"),
];

pub(in crate::features) fn voice(n: i32) -> Option<(&'static str, &'static str, &'static str)> {
    VOICES.get((n - 1) as usize).copied()
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Stations {
        pub list: gtk::Box,
        pub current: gtk::Label,
        pub motion: OnceCell<Anim>,
        pub sheen: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stations {
        const NAME: &'static str = "YamatoStations";
        type Type = super::Stations;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Stations {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.list.set_orientation(gtk::Orientation::Vertical);
            self.list.set_homogeneous(true);
            self.list.set_parent(&*obj);
            self.current.set_can_target(false);
            self.current.set_visible(false);
            self.current.add_css_class("stop-active");
            self.current.set_parent(&*obj);
            let anim = Anim::new(&*obj, 0.0, Motion::Quick).with_epsilon(0.001);
            let weak = obj.downgrade();
            anim.connect_update(move |_| {
                if let Some(obj) = weak.upgrade() {
                    obj.queue_draw();
                }
            });
            self.motion.get_or_init(|| anim);
        }

        fn dispose(&self) {
            self.list.unparent();
            self.current.unparent();
        }
    }

    impl WidgetImpl for Stations {
        fn measure(&self, orientation: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
            self.list.measure(orientation, size)
        }

        fn size_allocate(&self, w: i32, h: i32, base: i32) {
            self.list.allocate(w, h, base, None);
            if self.current.is_visible() {
                self.current.allocate(w / COUNT, h, -1, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let across = self.list.orientation() == gtk::Orientation::Horizontal;
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let span = if across { w } else { h };
            let step = span / COUNT as f32;
            if across { obj.snapshot_child(&self.list, snapshot); }
            if let Some(anim) = self.motion.get() {
                let center = step * (anim.value() as f32 + 0.5);
                // The trailing edge lags by a fraction of a stop as speed builds.
                let tail = (anim.velocity() as f32 * 0.009).clamp(-0.95, 0.95) * step;
                let height = (step - 4.0).clamp(1.0, 43.0);
                let top = (center - height * 0.5 - tail.max(0.0)).max(1.0);
                let bottom = (center + height * 0.5 - tail.min(0.0)).min(span - 1.0);
                if bottom > top {
                    let rect = if across {
                        let height = (h - 4.).min(step.max(20.)).min(26.);
                        graphene::Rect::new(top, (h - height) * 0.5, bottom - top, height)
                    } else {
                        graphene::Rect::new(1.0, top, w - 2.0, bottom - top)
                    };
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, if across { 7.5 } else { 9.0 }));
                    snapshot.append_color(&obj.color(), &rect);
                    if crate::anim::motion().highlight {
                        crate::glass::shine(snapshot, rect, (anim.velocity().abs() as f32 / 17.).min(1.));
                    }
                    let t = self.sheen.get();
                    if t > 0.0 {
                        let x = rect.x() + (rect.width() + 78.0) * t - 42.0;
                        let y = rect.y() + rect.height() * 0.5;
                        let clear = gdk::RGBA::new(1.0, 1.0, 1.0, 0.0);
                        let ink = gdk::RGBA::new(1.0, 0.85, 0.73, 0.42);
                        snapshot.append_linear_gradient(
                            &rect,
                            &graphene::Point::new(x - 20.0, y - 8.0),
                            &graphene::Point::new(x + 20.0, y + 8.0),
                            &[
                                gsk::ColorStop::new(0.0, clear),
                                gsk::ColorStop::new(0.5, ink),
                                gsk::ColorStop::new(1.0, clear),
                            ],
                        );
                    }
                    if across {
                        // The number rides the lens. It never changes to dark ink
                        // on a dark station before the highlight has arrived.
                        snapshot.save();
                        let x = (top + bottom - self.current.width() as f32) / 2.;
                        snapshot.translate(&graphene::Point::new(x.round(), 0.));
                        obj.snapshot_child(&self.current, snapshot);
                        snapshot.restore();
                    }
                    snapshot.pop();
                }
            }
            if !across { obj.snapshot_child(&self.list, snapshot); }
        }
    }
}

glib::wrapper! {
    pub struct Stations(ObjectSubclass<imp::Stations>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Stations {
    pub(super) fn signature(&self, shell: &Shell) -> gtk::Button {
        let names = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideUpDown)
            .transition_duration(175)
            .build();
        for (name, kana, _) in VOICES {
            for label in [name, kana] {
                let text = gtk::Label::builder().label(label).xalign(0.).css_classes(["mi-name", name]).build();
                names.add_named(&text, Some(label));
            }
        }
        let mark = gtk::Box::builder().css_classes(["mi-twin"]).valign(gtk::Align::Center).build();
        for _ in 0..2 { mark.append(&gtk::Box::builder().css_classes(["mi-fin"]).build()); }
        // Sliding labels must not change the pointer target underneath a stationary cursor.
        let content = gtk::Box::builder().spacing(8).can_target(false).build();
        content.append(&mark);
        content.append(&names);
        let button = gtk::Button::builder().child(&content).css_classes(["mi-signature"]).build();
        let weak = button.downgrade();
        let overview = t!("Workspace overview");
        let update = move |label: &gtk::Label| {
            let Some(button) = weak.upgrade() else { return };
            let id = label.label().parse().unwrap_or(1);
            let who = voice(id);
            button.set_visible(who.is_some());
            if let Some((name, kana, full)) = who {
                names.set_visible_child_name(if button.state_flags().contains(gtk::StateFlags::PRELIGHT) { kana } else { name });
                mark.set_css_classes(&["mi-twin", name]);
                let hint = format!("{id:02}  ·  {full}\n{overview}");
                button.set_tooltip_text(Some(&hint));
                button.update_property(&[gtk::accessible::Property::Label(&hint)]);
            }
        };
        update(&self.imp().current);
        let hover = update.clone();
        let label = self.imp().current.downgrade();
        button.connect_state_flags_changed(move |button, previous| {
            if (button.state_flags() ^ previous).contains(gtk::StateFlags::PRELIGHT)
                && let Some(label) = label.upgrade()
            {
                hover(&label);
            }
        });
        self.imp().current.connect_label_notify(update);
        let s = shell.clone();
        button.connect_clicked(move |_| {
            let _ = s.run_command(&["overview".into(), "workspaces".into()]);
        });
        util::set_pointer(&button);
        button
    }

    pub fn set_sheen(&self, value: f32) {
        self.imp().sheen.set(value);
        self.queue_draw();
    }
}

struct Stop {
    button: gtk::Button,
    number: gtk::Label,
    image: gtk::Image,
    app: RefCell<Option<String>>,
    face: Option<gtk::Stack>,
}

impl Stop {
    fn update_face(&self, read_numbers: bool) {
        let Some(face) = &self.face else { return };
        let slot = if !read_numbers && !self.button.has_css_class("urgent") && self.app.borrow().is_some() {
            "app"
        } else {
            "number"
        };
        face.set_visible_child_name(slot);
    }
}

fn focus(shell: &Shell, index: i32) {
    let reference = WorkspaceReferenceArg::Index(index.clamp(1, 255) as u8);
    shell.niri().action(Action::FocusWorkspace { reference });
}

pub fn build(shell: &Shell, monitor: &gdk::Monitor, horizontal: bool) -> Stations {
    let rail: Stations = glib::Object::new();
    if horizontal {
        rail.imp().list.set_orientation(gtk::Orientation::Horizontal);
        rail.imp().current.set_visible(true);
    }
    rail.add_css_class("stations");
    let output = monitor.connector().unwrap_or_default();
    let active = Rc::new(Cell::new(1));
    let mut stops = Vec::new();
    for i in 0..COUNT {
        let number = gtk::Label::builder().css_classes(["stop-number"]).build();
        let image = gtk::Image::builder().pixel_size(20).visible(false).build();
        let button = gtk::Button::builder().css_classes(["stop"]).build();
        let face = if horizontal {
            image.set_pixel_size(16);
            image.set_visible(true);
            let face = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade)
                .transition_duration(130).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
            face.add_named(&image, Some("app"));
            face.add_named(&number, Some("number"));
            button.set_child(Some(&face));
            Some(face)
        } else {
            let row = gtk::Box::builder().halign(gtk::Align::Center).spacing(4).build();
            row.append(&number);
            row.append(&image);
            button.set_child(Some(&row));
            None
        };
        util::set_pointer(&button);
        let (shell, at) = (shell.clone(), active.clone());
        button.connect_clicked(move |_| focus(&shell, (at.get() - 1) / COUNT * COUNT + i + 1));
        rail.imp().list.append(&button);
        stops.push(Stop { button, number, image, app: RefCell::default(), face });
    }
    let stops = Rc::new(stops);
    let hover = Rc::new(Cell::new(false));
    if horizontal {
        let pointer = gtk::EventControllerMotion::new();
        let update = {
            let (stops, hover) = (stops.clone(), hover.clone());
            move |show| {
                hover.set(show);
                for stop in stops.iter() { stop.update_face(show); }
            }
        };
        let enter = update.clone();
        pointer.connect_enter(move |_, _, _| enter(true));
        pointer.connect_leave(move |_| update(false));
        rail.add_controller(pointer);
    }
    let (s, at) = (shell.clone(), active.clone());
    on_scroll_steps(&rail, move |step| focus(&s, at.get() + step.signum()));
    let weak = rail.downgrade();
    let s = shell.clone();
    let free = t!("Empty workspace");
    shell.niri().subscribe(move |changed| {
        let Some(rail) = weak.upgrade() else { return glib::ControlFlow::Break };
        if !changed.windows && !changed.workspaces {
            return glib::ControlFlow::Continue;
        }
        let state = s.niri().state();
        let list = if s.niri().backend() == Backend::Hyprland {
            state.workspaces.workspaces.values().collect()
        } else {
            niri::workspaces_on(&state, &output)
        };
        let index = list
            .iter()
            .find(|w| w.is_active && w.output.as_deref() == Some(output.as_str()))
            .map_or(1, |w| i32::from(w.idx).max(1));
        let group = (index - 1) / COUNT * COUNT;
        if horizontal {
            let label = format!("{index:02}");
            if rail.imp().current.label() != label {
                rail.set_css_classes(&["stations", voice(index).map_or("bank", |v| v.0)]);
                rail.imp().current.set_label(&label);
            }
        }
        if active.replace(index) != index
            && let Some(anim) = rail.imp().motion.get()
        {
            anim.animate_to(f64::from(index - group - 1));
        }
        for (i, stop) in stops.iter().enumerate() {
            let n = group + i as i32 + 1;
            let ws = list.iter().find(|w| i32::from(w.idx) == n);
            let window = ws.and_then(|w| {
                let windows = &state.windows.windows;
                w.active_window_id
                    .and_then(|id| windows.get(&id))
                    .or_else(|| windows.values().find(|win| win.workspace_id == Some(w.id)))
            });
            let app = window.and_then(|win| win.app_id.as_deref()).filter(|a| !a.is_empty());
            let number = format!("{n:02}");
            if stop.number.label() != number {
                stop.number.set_label(&number);
            }
            set_class(&stop.button, "here", n == index);
            set_class(&stop.button, "occupied", window.is_some());
            set_class(&stop.button, "urgent", ws.is_some_and(|w| w.is_urgent));
            if stop.app.borrow().as_deref() != app {
                stop.app.replace(app.map(str::to_owned));
                if let Some(class) = app {
                    stop.image.set_from_gicon(&ii_bar::app_icon(class));
                }
                if !horizontal { stop.image.set_visible(app.is_some()); }
            }
            stop.update_face(hover.get());
            let tip = window.and_then(|w| w.title.as_deref()).unwrap_or(free);
            let tip = match (horizontal, voice(n)) {
                (true, Some((_, _, full))) => format!("{n:02}  ·  {full}\n{tip}"),
                _ => format!("{n:02}  ·  {tip}"),
            };
            if stop.button.tooltip_text().as_deref() != Some(&tip) {
                stop.button.set_tooltip_text(Some(&tip));
                stop.button.update_property(&[gtk::accessible::Property::Label(&tip)]);
            }
        }
        glib::ControlFlow::Continue
    });
    rail
}

#[test]
fn signatures_are_bound_to_the_first_bank() {
    assert_eq!(voice(1), Some(("Miku", "ミク", "Hatsune Miku")));
    assert_eq!(voice(4), Some(("Teto", "テト", "Kasane Teto")));
    assert!((1..=COUNT).all(|i| voice(i).is_some()));
    assert_eq!(voice(11), None);
}
