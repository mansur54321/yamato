//! A single moving lens per surface. Input stays on the original widgets.
//! Position, curvature, pressure and reflected light advance on one frame clock.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{
    gdk, glib,
    graphene::{Point, Rect},
    gsk,
    prelude::*,
};

use crate::anim::{self, Motion, Spring, SpringParams};
use crate::widgets::{Reveal, RevealBin};

#[derive(Clone, Copy, Default)]
struct Lens {
    x: Spring,
    y: Spring,
    w: Spring,
    h: Spring,
    light_x: Spring,
    light_y: Spring,
    amount: Spring,
    pressure: Spring,
}

fn settle(s: &mut Spring) {
    s.value = s.target;
    s.velocity = 0.;
}

impl Lens {
    fn aim(&mut self, r: Rect, pointer: Point) {
        let (x, y) = (r.x() + r.width() / 2., r.y() + r.height() / 2.);
        let dx = ((pointer.x() - x) / r.width().max(1.)).clamp(-0.5, 0.5);
        let dy = ((pointer.y() - y) / r.height().max(1.)).clamp(-0.5, 0.5);
        // Carry momentum along a row or column, never diagonally across
        // unrelated controls. Within a button only the reflection moves.
        let travel_x = (self.x.target as f32 - x).abs();
        let travel_y = (self.y.target as f32 - y).abs();
        let row = travel_y <= 8. && travel_x <= (0.5 * (self.w.target as f32 + r.width()) + 68.).min(178.);
        let column = travel_x <= 12. && travel_y <= (0.5 * (self.h.target as f32 + r.height()) + 16.).min(100.);
        let jump = (self.amount.value < 0.015 && self.amount.target == 0.)
            || !(row || column)
            || (self.w.target - f64::from(r.width())).abs() > 140.;
        self.x.target = f64::from(x);
        self.y.target = f64::from(y);
        self.light_x.target = dx as f64;
        self.light_y.target = dy as f64;
        self.w.target = r.width() as f64;
        self.h.target = r.height() as f64;
        self.amount.target = 1.;
        if jump {
            for s in [&mut self.x, &mut self.y, &mut self.light_x, &mut self.light_y, &mut self.w, &mut self.h] {
                settle(s);
            }
            self.w.value *= 0.94;
            self.h.value *= 0.94;
            self.amount = Spring { target: 1., ..Spring::default() };
            self.pressure = Spring::default();
        }
    }

    fn step(&mut self, dt: f64, quick: SpringParams) -> bool {
        let mut moving = false;
        for s in [&mut self.x, &mut self.y, &mut self.w, &mut self.h] {
            s.step(quick, dt);
            if s.settled(0.055) {
                settle(s);
            } else {
                moving = true;
            }
        }
        for s in [&mut self.amount, &mut self.light_x, &mut self.light_y, &mut self.pressure] {
            s.step(quick, dt);
            if s.settled(0.002) {
                settle(s);
            } else {
                moving = true;
            }
        }
        moving
    }

    fn destination(&self) -> Rect {
        Rect::new(
            (self.x.target - self.w.target / 2.) as f32, (self.y.target - self.h.target / 2.) as f32,
            self.w.target as f32, self.h.target as f32,
        )
    }

    fn bounds(&self) -> Rect {
        // The trailing edge lags the leading edge. Conservation of area
        // slightly narrows the other axis as the lens stretches.
        let (w, h) = (self.w.value.max(2.) as f32, self.h.value.max(2.) as f32);
        let dx = (self.x.velocity as f32 * 0.006).clamp(-w.min(22.), w.min(22.));
        let dy = (self.y.velocity as f32 * 0.006).clamp(-h.min(17.), h.min(17.));
        let k = 0.95 + 0.05 * self.amount.value.clamp(0., 1.) as f32 - 0.05 * self.pressure.value.clamp(0., 1.) as f32;
        let width = (w * k * (1. - 0.13 * dy.abs() / h) + dx.abs()).max(2.);
        let height = (h * k * (1. - 0.13 * dx.abs() / w) + dy.abs()).max(2.);
        Rect::new(self.x.value as f32 - (width + dx) * 0.5, self.y.value as f32 - (height + dy) * 0.5, width, height)
    }
}

#[derive(Default)]
pub(crate) struct Field {
    lens: Cell<Lens>,
    control: glib::WeakRef<gtk::Widget>,
    pointer: Cell<Option<Point>>,
    clip: Cell<Option<Rect>>,
    clock: RefCell<Option<gtk::TickCallbackId>>,
    owner: glib::WeakRef<gtk::Widget>,
}

impl Field {
    pub fn attach(owner: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let field = Rc::new(Self { owner: owner.as_ref().downgrade(), ..Default::default() });
        let hover = gtk::EventControllerMotion::new();
        hover.set_propagation_phase(gtk::PropagationPhase::Capture);
        hover.set_propagation_limit(gtk::PropagationLimit::SameNative);
        let f = field.clone();
        hover.connect_enter(move |_, x, y| f.point(x, y));
        let f = field.clone();
        hover.connect_motion(move |_, x, y| f.point(x, y));
        let f = field.clone();
        hover.connect_leave(move |_| {
            f.pointer.set(None);
            f.leave();
        });
        owner.add_controller(hover);

        let weak = Rc::downgrade(&field);
        anim::watch_enabled(owner, move |enabled| {
            if !enabled && let Some(field) = weak.upgrade() {
                field.pointer.set(None);
                field.clear_hover();
                if let Some(owner) = field.owner.upgrade() { owner.queue_draw(); }
            }
        });

        // Observe before the window's shortcuts consume Tab and arrows.
        // Popovers on another native surface handle their own input.
        let input = gtk::EventControllerLegacy::new();
        input.set_propagation_phase(gtk::PropagationPhase::Capture);
        input.set_propagation_limit(gtk::PropagationLimit::SameNative);
        let f = field.clone();
        input.connect_event(move |_, event| {
            if anim::motion().highlight {
                match event.event_type() {
                    gdk::EventType::ButtonPress => f.press(true),
                    gdk::EventType::ButtonRelease => f.press(false),
                    gdk::EventType::TouchBegin | gdk::EventType::TouchUpdate => {
                        if let Some((x, y)) = event.position() {
                            f.point(x, y);
                            f.press(true);
                        }
                    }
                    gdk::EventType::TouchEnd | gdk::EventType::TouchCancel | gdk::EventType::GrabBroken => {
                        f.pointer.set(None);
                        f.leave();
                    }
                    gdk::EventType::KeyPress | gdk::EventType::Scroll => f.clear_hover(),
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        if let Some(root) = owner.root() {
            root.add_controller(input);
        }
        let f = field.clone();
        owner.connect_unmap(move |_| {
            f.clear_hover();
            f.pointer.set(None);
        });
        field
    }

    fn clear_hover(&self) {
        if self.clip.get().is_none() && self.clock.borrow().is_none() { return; }
        if let Some(id) = self.clock.take() { id.remove(); }
        self.control.set(None);
        self.clip.set(None);
        self.lens.set(Lens::default());
        if let Some(owner) = self.owner.upgrade().filter(|w| w.is_mapped()) { owner.queue_draw(); }
    }

    fn point(self: &Rc<Self>, x: f64, y: f64) {
        if !anim::motion().highlight { return; }
        let point = Point::new(x as f32, y as f32);
        // GTK replays the previous coordinates during keyboard navigation.
        if self.pointer.replace(Some(point)) == Some(point) { return; }
        let Some(owner) = self.owner.upgrade() else { return };
        let Some(w) = owner.pick(x, y, gtk::PickFlags::DEFAULT).and_then(|start| {
            std::iter::successors(Some(start), |w| w.parent())
                .take_while(|w| *w != owner && !w.is::<gtk::Popover>())
                .find(|w| {
                    w.is::<gtk::Button>() || w.is::<gtk::Switch>() || w.is::<gtk::ListBoxRow>()
                        || ["tray-item", "keyboard", "rail-weather", "mi-album", "media-chip",
                            "glass-target", "pref-module", "clock-row", "horizon-time"]
                            .iter().any(|name| w.has_css_class(name))
                })
        }) else { return self.leave() };
        let Some((rect, clip)) = target_bounds(&w, &owner) else { return self.leave() };
        if !rect.contains_point(&point) { return self.leave(); }
        let mut lens = self.lens.get();
        if self.clip.replace(Some(clip)) != Some(clip) {
            lens = Lens::default();
        } else if self.control.upgrade().as_ref() != Some(&w) {
            lens.pressure = Spring::default();
        }
        self.control.set(Some(&w));
        lens.aim(rect.inset_r(1., 1.), point);
        self.lens.set(lens);
        self.start();
    }

    fn press(self: &Rc<Self>, down: bool) {
        let mut lens = self.lens.get();
        if lens.amount.target == 0. || (lens.pressure.target > 0.) == down {
            return;
        }
        lens.pressure.target = if down { 1. } else { 0. };
        lens.pressure.velocity = if down { 8. } else { -8. };
        self.lens.set(lens);
        self.start();
    }

    fn leave(self: &Rc<Self>) {
        let mut lens = self.lens.get();
        if lens.amount.target == 0. { return; }
        lens.pressure.target = 0.;
        lens.amount.target = 0.;
        self.lens.set(lens);
        self.start();
    }

    fn start(self: &Rc<Self>) {
        if self.clock.borrow().is_some() {
            return;
        }
        let Some(owner) = self.owner.upgrade().filter(|w| w.is_mapped()) else { return };
        let weak = Rc::downgrade(self);
        let previous = Cell::new(glib::monotonic_time());
        let id = owner.add_tick_callback(move |owner, _| {
            let Some(field) = weak.upgrade() else { return glib::ControlFlow::Break };
            let now = glib::monotonic_time();
            let dt = ((now - previous.replace(now)) as f64 / 1_000_000.).clamp(0., 0.05);
            let mut lens = field.lens.get();
            if !anim::motion().highlight {
                field.clock.take();
                field.clear_hover();
                return glib::ControlFlow::Break;
            }
            let moving = lens.step(dt, anim::params(Motion::Quick));
            field.lens.set(lens);
            owner.queue_draw();
            if moving {
                glib::ControlFlow::Continue
            } else {
                field.clock.take();
                glib::ControlFlow::Break
            }
        });
        self.clock.replace(Some(id));
    }

    pub fn draw(&self, snap: &gtk::Snapshot, owner: &RevealBin) {
        let lens = self.lens.get();
        let amount = lens.amount.value.clamp(0., 1.) as f32;
        if amount < 0.008 { return; }
        let Some(w) = self.control.upgrade() else { return };
        let Some((rect, clip)) = target_bounds(&w, owner.upcast_ref()) else { return };
        if lens.amount.target > 0. && self.pointer.get().is_none_or(|p| !rect.contains_point(&p)) {
            return;
        }
        // Follow allocation changes (tray updates, moving rows) without
        // sampling or rescaling the content underneath the reflection.
        let bounds = if rect.inset_r(1., 1.) == lens.destination() {
            lens.bounds()
        } else {
            rect.inset_r(1., 1.)
        };
        let Some(r) = bounds.intersection(&clip) else { return };
        if r.width() < 3. || r.height() < 3. { return; }
        let radius = (r.height() * 0.42).min(r.width() * 0.46).min(14.);
        let shape = gsk::RoundedRect::from_rect(r, radius);
        let c = center(r);
        let spec = Point::new(
            c.x() + r.width() * lens.light_x.value as f32 * 0.86,
            c.y() + r.height() * lens.light_y.value as f32 * 0.70,
        );
        let press = lens.pressure.value.clamp(0., 1.) as f32;
        let t = amount * (0.11 + 0.06 * press);
        snap.push_rounded_clip(&shape);
        light(snap, r, spec, r.width().clamp(32., 140.), r.height() * 1.4, t);
        snap.pop();
    }
}

/// Only actual controls get a lens. Large artwork and the current workspace
/// already have their own indicators. Never paint past a scrolling viewport.
fn target_bounds(widget: &gtk::Widget, owner: &gtk::Widget) -> Option<(Rect, Rect)> {
    if !widget.is_mapped() || !widget.is_sensitive() || !widget.is_ancestor(owner)
        || widget.native() != owner.native() || widget.has_css_class("here")
        || widget.has_css_class("panel-open") || widget.has_css_class("picked")
        || widget.has_css_class("selected") || widget.has_css_class("current")
        || widget.state_flags().intersects(gtk::StateFlags::SELECTED | gtk::StateFlags::CHECKED)
    {
        return None;
    }
    let rect = widget.compute_bounds(owner)?;
    if !(6.0..=540.).contains(&rect.width()) || !(6.0..=98.).contains(&rect.height()) {
        return None;
    }
    let mut clip = Rect::new(0., 0., owner.width() as f32, owner.height() as f32);
    for parent in std::iter::successors(widget.parent(), |p| p.parent()).take_while(|p| p != owner) {
        if parent.has_css_class("mi-group") || parent.has_css_class("mi-player")
            || parent.is::<gtk::ScrolledWindow>() || parent.is::<gtk::Viewport>()
        {
            clip = clip.intersection(&parent.compute_bounds(owner)?)?;
        }
    }
    let visible = rect.intersection(&clip)?;
    (visible.width() >= 6. && visible.height() >= 6.).then_some((visible, clip))
}

pub fn shine(snapshot: &gtk::Snapshot, rect: Rect, motion: f32) {
    if motion < 0.01 { return; }
    let at = Point::new(rect.x() + rect.width() * (0.26 + 0.65 * motion), rect.y());
    light(snapshot, rect, at, 42., 27., 0.23 * motion);
    snapshot.append_linear_gradient(
        &rect,
        &Point::new(rect.x(), rect.y()),
        &Point::new(rect.x(), rect.y() + rect.height()),
        &[
            gsk::ColorStop::new(0., gdk::RGBA::new(1., 1., 1., 0.26 * motion)),
            gsk::ColorStop::new(0.46, gdk::RGBA::new(1., 1., 1., 0.)),
            gsk::ColorStop::new(1., gdk::RGBA::new(0.76, 1., 1., 0.07 * motion)),
        ],
    );
}

fn center(r: Rect) -> Point {
    Point::new(r.x() + 0.5 * r.width(), r.y() + 0.5 * r.height())
}

fn light(snap: &gtk::Snapshot, r: Rect, at: Point, w: f32, h: f32, opacity: f32) {
    snap.append_radial_gradient(
        &r,
        &at,
        w,
        h,
        0.,
        1.,
        &[
            gsk::ColorStop::new(0., gdk::RGBA::new(0.47, 1., 0.98, opacity)),
            gsk::ColorStop::new(1., gdk::RGBA::new(0.47, 1., 0.98, 0.)),
        ],
    );
}

fn edge(snap: &gtk::Snapshot, shape: &gsk::RoundedRect, t: f32) {
    let high = gdk::RGBA::new(0.90, 1., 1., 0.53 * t);
    let side = gdk::RGBA::new(0.72, 0.96, 1., 0.20 * t);
    let base = gdk::RGBA::new(0.42, 0.97, 0.94, 0.36 * t);
    snap.append_border(shape, &[1.; 4], &[high, side, base, side]);
}

fn pivot(owner: &RevealBin, r: Rect) -> Point {
    if owner.side_origin() {
        let at = match owner.origin() {
            Some((true, inset)) => inset,
            Some((false, inset)) => owner.height() as f32 - inset,
            None => center(r).y(),
        };
        let cap = (r.height() * 0.5).min(18.);
        return Point::new(r.x(), at.clamp(r.y() + cap, (r.y() + r.height() - cap).max(r.y() + cap)));
    }
    let x = match owner.origin() {
        Some((true, gap)) => gap,
        Some((false, gap)) => owner.width() as f32 - gap,
        None => center(r).x(),
    };
    let inset = (r.width() * 0.5).min(18.);
    Point::new(x.clamp(r.x() + inset, (r.x() + r.width() - inset).max(r.x() + inset)), r.y())
}

fn opening(r: Rect, source: Point, progress: f32) -> Rect {
    let p = progress.clamp(0., 1.);
    let across = 1. - (1. - p).powi(2);
    let width = r.width() * across;
    let height = r.height() * p;
    let x = source.x() + (center(r).x() - source.x()) * across;
    let y = source.y() + (center(r).y() - source.y()) * p;
    Rect::new(x - width * 0.5, y - height * 0.5, width, height)
}

/// Grow a rounded opening from the anchor. The content moves behind the
/// opening at its own aspect ratio instead of fitting text into a thin strip.
pub fn unfold(snap: &gtk::Snapshot, owner: &RevealBin, child: &gtk::Widget, mode: Reveal, progress: f32) {
    let Some(r) = child.compute_bounds(owner) else { return };
    if progress < 0.001 || r.width() < 1. || r.height() < 1. {
        return;
    }
    let p = progress.clamp(0., 1.);
    let source = if owner.origin().is_some() {
        pivot(owner, r)
    } else {
        match mode {
            Reveal::Down => Point::new(center(r).x(), r.y()),
            Reveal::Up => Point::new(center(r).x(), r.y() + r.height()),
            Reveal::Left => Point::new(r.x(), center(r).y()),
            Reveal::Right => Point::new(r.x() + r.width(), center(r).y()),
            _ => center(r),
        }
    };
    // Start with a narrow opening directly under the source. Widen before
    // extending down. The same path in reverse returns to the same button.
    let attached = anim::motion().highlight && owner.origin().is_some();
    let bounds = opening(r, source, p);
    let radius = (16. + (1. - p) * 12.).min(bounds.height().min(bounds.width()) * 0.5);
    let clip = gsk::RoundedRect::from_rect(bounds, radius);
    let clipped = p < 0.996;
    if clipped { snap.push_rounded_clip(&clip); }
    let fade = (p / 0.54).min(1.);
    let fade = fade * fade * (3. - 2. * fade);
    if fade < 1. { snap.push_opacity(f64::from(fade)); }
    let travel = (76. / r.width().max(r.height())).min(0.145);
    let scale = 1. + travel * (progress.min(1.1) - 1.);
    snap.save();
    snap.translate(&source);
    snap.scale(scale, scale);
    snap.translate(&Point::new(-source.x(), -source.y()));
    owner.moving_card(child, snap);
    snap.restore();
    // The reflection and content must share the same opacity group.
    if clipped && attached {
        let at = Point::new(source.x(), bounds.y() + bounds.height() * 0.18);
        light(snap, bounds, at, bounds.width().min(225.), 54., 0.18 * (1. - p));
    }
    if fade < 1. { snap.pop(); }
    if clipped {
        snap.pop();
    }
}

/// The small card is on the desktop layer, while the detailed player is an
/// overlay. Match the geometry once, and move pieces of the same render node
/// into place without reparenting controls or resizing a Wayland surface.
pub(crate) struct Expansion {
    from: Rect,
    pieces: Vec<(Rect, gtk::WidgetPaintable, bool)>,
    cover: Option<gtk::WidgetPaintable>,
}

fn find(root: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if root.has_css_class(class) {
        return Some(root.clone());
    }
    std::iter::successors(root.first_child(), |w| w.next_sibling()).find_map(|w| find(&w, class))
}

fn interpolate(a: Rect, b: Rect, p: f32) -> Rect {
    let mix = |x: f32, y: f32| x + p * (y - x);
    Rect::new(mix(a.x(), b.x()), mix(a.y(), b.y()), mix(a.width(), b.width()), mix(a.height(), b.height()))
}

impl Expansion {
    pub fn new(source: &gtk::Widget, player: &gtk::Widget, x: f32, y: f32) -> Self {
        let own = source
            .compute_bounds(source)
            .unwrap_or_else(|| Rect::new(0., 0., source.width() as f32, source.height() as f32));
        let from = Rect::new(x, y, own.width(), own.height());
        let mut pieces = Vec::new();
        let mut cover = None;
        for (start, end) in [
            ("sleeve", "studio-cover"),
            ("liner", "media-info"),
            ("desk-spectrum", "media-cava"),
            ("mi-timeline", "studio-seek"),
            ("desk-prev", "media-prev"),
            ("desk-play", "media-play"),
            ("desk-next", "media-next"),
        ] {
            let Some(src) = find(source, start).filter(|w| w.is_mapped()) else { continue };
            let Some(dst) = find(player, end) else { continue };
            let Some(r) = src.compute_bounds(source) else { continue };
            let art = start == "sleeve";
            if art {
                cover = Some(gtk::WidgetPaintable::new(Some(&src)));
            }
            pieces.push((
                Rect::new(r.x() + x - own.x(), r.y() + y - own.y(), r.width(), r.height()),
                gtk::WidgetPaintable::new(Some(&dst)),
                art,
            ));
        }
        Self { from, pieces, cover }
    }

    pub fn draw(&self, snap: &gtk::Snapshot, owner: &RevealBin, child: &gtk::Widget, progress: f32) {
        let Some(dest) = child.compute_bounds(owner) else { return };
        let p = progress.clamp(0., 1.);
        if p < 0.001 {
            return;
        }
        // The final node must not appear until all travelling pieces share
        // its exact coordinates, otherwise names and buttons double up.
        let travel = (p / 0.86).min(1.);
        let r = interpolate(self.from, dest, travel);
        let plate = gsk::RoundedRect::from_rect(r, 18. + 4. * p);
        let finish = ((p - 0.86) / 0.14).clamp(0., 1.);
        snap.push_rounded_clip(&plate);
        snap.append_color(&gdk::RGBA::new(0.049, 0.078, 0.13, 0.98), &r);
        light(snap, r, Point::new(r.x() + 32., r.y()), r.width() * 0.66, r.height(), 0.15);
        if finish < 1. {
            for (from, target, art) in &self.pieces {
                let Some(widget) = target.widget().filter(|w| w.is_mapped()) else { continue };
                let Some(to) = widget.compute_bounds(owner) else { continue };
                if to.width() < 1. || to.height() < 1. {
                    continue;
                }
                let piece = interpolate(*from, to, if *art { travel } else { travel * (0.79 + 0.21 * travel) });
                snap.push_rounded_clip(&gsk::RoundedRect::from_rect(piece, if *art { 9. + p * 7. } else { 1. }));
                snap.save();
                snap.translate(&Point::new(piece.x(), piece.y()));
                if *art && let Some(cover) = &self.cover {
                    cover.snapshot(snap, piece.width().into(), piece.height().into());
                } else {
                    target.snapshot(snap, piece.width().into(), piece.height().into());
                }
                snap.restore();
                snap.pop();
            }
        }
        if finish > 0. {
            // Only snapshot the full expanded player tree during the final crossfade.
            let frame = gtk::Snapshot::new();
            owner.snapshot_child(child, &frame);
            if let Some(node) = frame.to_node() {
                if finish >= 0.999 {
                    snap.append_node(&node);
                } else {
                    snap.push_opacity(finish as f64);
                    snap.append_node(&node);
                    snap.pop();
                }
            }
        }
        snap.pop();
        edge(snap, &plate, 1. - finish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_is_reversible_and_finishes_exactly_on_the_card() {
        let card = Rect::new(10., 10., 480., 360.);
        let at = Point::new(433., 10.);
        assert_eq!(opening(card, at, 1.), card);
        assert_eq!(opening(card, at, 1.05), card);
        let cap = opening(card, at, 0.);
        assert_eq!(center(cap), at);
        assert_eq!((cap.width(), cap.height()), (0., 0.));
        let mut previous = cap;
        for i in 1..=100 {
            let rect = opening(card, at, i as f32 / 100.);
            assert!(rect.width() >= previous.width() && rect.height() >= previous.height());
            previous = rect;
        }
    }

    #[test]
    fn reflection_moves_without_shifting_or_scaling_text() {
        let mut lens = Lens::default();
        let r = Rect::new(36., 12., 106., 32.);
        let quick = SpringParams::new(1320., 0.82);
        lens.aim(r, center(r));
        assert!((0..180).any(|_| !lens.step(0.005, quick)));
        for x in [37., 128., 87., 60., 139.] {
            lens.aim(r, Point::new(x, 18.));
            for _ in 0..10 {
                lens.step(0.005, quick);
                assert_eq!(lens.bounds(), r);
            }
        }
        assert!(lens.light_x.value > 0.);
    }

    #[test]
    fn switching_regions_resets_pressure_and_travel() {
        for hz in [60., 144., 200.] {
            let mut lens = Lens::default();
            let quick = SpringParams::new(1320., 0.82);
            lens.aim(Rect::new(10., 6., 44., 30.), Point::new(12., 20.));
            for _ in 0..18 { lens.step(1. / hz, quick); }
            lens.pressure = Spring { value: 1., velocity: 2., target: 1. };
            let next = Rect::new(86., 122., 198., 38.);
            lens.aim(next, center(next));
            assert_eq!(lens.pressure.value, 0.);
            assert_eq!(lens.pressure.target, 0.);
            assert_eq!(lens.amount.value, 0.);
            assert_eq!(lens.destination(), next);
            assert_eq!(lens.x.velocity, 0.);
            assert_eq!(lens.y.velocity, 0.);
            assert!((0..150).any(|_| !lens.step(1. / hz, quick)));
            assert_eq!(lens.bounds(), next);
        }
    }

    #[test]
    fn retargeting_keeps_velocity_and_stops_at_idle() {
        let mut field = Lens::default();
        let params = SpringParams::new(1270., 0.80);
        let target = |x| Rect::new(x, 5., 38., 32.);
        field.aim(target(50.), center(target(50.)));
        field.aim(target(112.), center(target(112.)));
        for _ in 0..14 {
            field.step(0.005, params);
        }
        let speed = field.x.velocity;
        assert!(speed > 0.);
        field.aim(target(10.), center(target(10.)));
        assert_eq!(speed, field.x.velocity);
        assert!((0..160).any(|_| !field.step(0.005, params)));
        assert_eq!(field.x.value, 29.);
        assert_eq!(field.bounds(), target(10.));
    }
}
