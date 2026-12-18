//! The full-screen edge glow of Devil Trigger and JACKPOT!: an overlay layer surface
//! with an empty input region (clicks pass through), mapped only while it glows.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{cairo, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::widgets::{MotionBin, set_class};
use crate::anim::{self, Anim, Motion};
use crate::app::Shell;

/// How long the glow stays at full strength between rising and fading.
const EDGE_HOLD: Duration = Duration::from_millis(80);
const JACKPOT_HOLD: Duration = Duration::from_millis(900);
/// With animations off the glow would vanish at once; keep it up this long.
const STATIC_HOLD: Duration = Duration::from_millis(500);
/// Whatever happens to the animation, the surface is unmapped after this.
const SAFETY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Red,
    Gold,
}

mod glow_imp {
    use super::*;

    #[derive(Default)]
    pub struct Glow {
        pub level: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Glow {
        const NAME: &'static str = "YamatoAgendaGlow";
        type Type = super::Glow;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("flashglow");
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for Glow {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Glow {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let level = self.level.get().clamp(0.0, 1.0);
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if level > 0.001 && w > 0.0 && h > 0.0 {
                let color = obj.color();
                let edge = gsk::RoundedRect::from_rect(graphene::Rect::new(0.0, 0.0, w, h), 0.0);
                let glow = color.with_alpha(color.alpha() * 0.8 * level);
                snapshot.append_inset_shadow(&edge, &glow, 0.0, 0.0, 4.0, 120.0);
                let line = color.with_alpha(color.alpha() * level);
                snapshot.append_border(&edge, &[3.0; 4], &[line; 4]);
            }
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// An inset glow and a line along all four edges in its CSS colour.
    pub struct Glow(ObjectSubclass<glow_imp::Glow>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Glow {
    fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        child.set_parent(&obj);
        obj
    }

    fn set_level(&self, level: f32) {
        if self.imp().level.replace(level) != level {
            self.queue_draw();
        }
    }
}

pub struct Flash {
    window: gtk::Window,
    glow: Glow,
    label: gtk::Label,
    label_bin: MotionBin,
    level: Anim,
    pop: Anim,
    hold: Cell<Duration>,
    /// Shown but not mapped yet: the glow rises once the surface maps.
    pending: Cell<bool>,
    hold_timer: RefCell<Option<glib::SourceId>>,
    safety: RefCell<Option<glib::SourceId>>,
}

/// Flashes the screen edges of the focused output, with an optional big label.
pub fn show(shell: &Shell, tone: Tone, label: Option<&str>) {
    let flash = shell.get::<Flash>().unwrap_or_else(|| {
        let flash = Flash::new(shell);
        shell.provide(flash.clone());
        flash
    });
    flash.start(shell, tone, label);
}

impl Flash {
    fn new(shell: &Shell) -> Rc<Self> {
        let label = gtk::Label::builder().css_classes(["flash-jackpot", "display"]).build();
        let label_bin = MotionBin::new(&label);
        label_bin.set_halign(gtk::Align::Center);
        label_bin.set_valign(gtk::Align::Center);
        label_bin.set_visible(false);
        let glow = Glow::new(&label_bin);
        glow.set_can_target(false);

        let window = gtk::Window::builder()
            .application(shell.app())
            .css_classes(["yamato-flash"])
            .child(&glow)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some("yamato-flash"));
        window.set_layer(Layer::Overlay);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::None);
        window.connect_map(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });

        let flash = Rc::new(Flash {
            level: Anim::new(&glow, 0.0, Motion::Quick).with_epsilon(0.01),
            pop: Anim::new(&label_bin, 1.0, Motion::Pop),
            window,
            glow,
            label,
            label_bin,
            hold: Cell::new(EDGE_HOLD),
            pending: Cell::new(false),
            hold_timer: RefCell::new(None),
            safety: RefCell::new(None),
        });
        let weak = Rc::downgrade(&flash);
        flash.level.connect_update(move |v| {
            if let Some(flash) = weak.upgrade() {
                flash.glow.set_level(v as f32);
                flash.label_bin.set_alpha(v as f32);
            }
        });
        let weak = Rc::downgrade(&flash);
        flash.pop.connect_update(move |v| {
            if let Some(flash) = weak.upgrade() {
                flash.label_bin.set_scale(v as f32);
            }
        });
        let weak = Rc::downgrade(&flash);
        flash.glow.connect_map(move |_| {
            if let Some(flash) = weak.upgrade()
                && flash.pending.take()
            {
                flash.rise();
            }
        });
        let weak = Rc::downgrade(&flash);
        shell.connect_locked(move |&locked| {
            let Some(flash) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if locked {
                flash.hide();
            }
            glib::ControlFlow::Continue
        });
        flash
    }

    fn start(self: &Rc<Self>, shell: &Shell, tone: Tone, label: Option<&str>) {
        if shell.locked() {
            return;
        }
        log::debug!("flash: {tone:?}");
        set_class(&self.glow, "flash-red", tone == Tone::Red);
        set_class(&self.glow, "flash-gold", tone == Tone::Gold);
        self.label_bin.set_visible(label.is_some());
        if let Some(text) = label {
            self.label.set_label(text);
        }
        self.hold.set(if label.is_some() { JACKPOT_HOLD } else { EDGE_HOLD });
        if let Some(id) = self.hold_timer.take() {
            id.remove();
        }
        self.arm_safety();
        if self.window.is_visible() && self.glow.is_mapped() {
            self.rise();
            return;
        }
        self.pending.set(true);
        if let Some(monitor) = shell.focused_monitor() {
            self.window.set_monitor(Some(&monitor));
        }
        self.level.jump(0.0);
        self.window.present();
    }

    fn rise(self: &Rc<Self>) {
        if self.label_bin.is_visible() {
            self.pop.jump(0.4);
            self.pop.animate_to(1.0);
        }
        let weak = Rc::downgrade(self);
        self.level.animate_to_then(1.0, move || {
            let Some(flash) = weak.upgrade() else {
                return;
            };
            let hold = flash.hold.get();
            let hold = if anim::motion().enabled { hold } else { hold.max(STATIC_HOLD) };
            let weak = Rc::downgrade(&flash);
            let id = glib::timeout_add_local_once(hold, move || {
                if let Some(flash) = weak.upgrade() {
                    flash.hold_timer.take();
                    flash.fall();
                }
            });
            if let Some(old) = flash.hold_timer.replace(Some(id)) {
                old.remove();
            }
        });
    }

    fn fall(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.level.animate_to_then(0.0, move || {
            if let Some(flash) = weak.upgrade() {
                flash.hide();
            }
        });
    }

    fn hide(&self) {
        self.pending.set(false);
        if let Some(id) = self.hold_timer.take() {
            id.remove();
        }
        if let Some(id) = self.safety.take() {
            id.remove();
        }
        if self.window.is_visible() {
            self.window.set_visible(false);
            log::debug!("flash: unmapped");
        }
        // Unmapped, this jumps to 0 and drops a done callback a stalled frame clock
        // left behind, so the next flash starts clean.
        self.level.animate_to(0.0);
    }

    fn arm_safety(self: &Rc<Self>) {
        if let Some(id) = self.safety.take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SAFETY, move || {
            if let Some(flash) = weak.upgrade() {
                flash.safety.take();
                flash.hide();
            }
        });
        *self.safety.borrow_mut() = Some(id);
    }
}
