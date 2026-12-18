//! The cat's neighbours, for styles with `cat = true`, all small mono ASCII that
//! redraws only while shown: a bird on a wire beside the indicators and a weather
//! sprite in place of the icon.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{glib, prelude::*};

use crate::app::Shell;
use crate::features::audio::pulse::Audio;
use crate::features::media::mpris::{Media, Status as PlayStatus};
use crate::features::notifications::{Event, Notifications};

/// Calls `show` with whether the style wants the cat and its neighbours, now and
/// on every style change while `owner` lives.
pub fn follow_style(shell: &Shell, owner: &impl IsA<gtk::Widget>, show: impl Fn(bool) + 'static) {
    show(shell.style().show_cat());
    let (s, weak) = (shell.clone(), owner.as_ref().downgrade());
    shell.style().connect_changed(move |_| {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        show(s.style().meta().cat);
        glib::ControlFlow::Continue
    });
}

/// A two-line mono label redrawn by `draw` every `every` ONLY while it is mapped
/// (0 wakeups when hidden or when the style has `cat = false`).
fn sprite(class: &str, every: Duration, draw: impl Fn() -> String + 'static) -> gtk::Label {
    let label = gtk::Label::builder()
        .css_classes(["ii-toy", class])
        .justify(gtk::Justification::Left)
        .valign(gtk::Align::Center)
        .build();
    let draw = Rc::new(draw);
    label.set_label(&draw());
    let timer: Rc<std::cell::RefCell<Option<glib::SourceId>>> = Rc::default();
    let (t_map, d_map) = (timer.clone(), draw.clone());
    label.connect_map(move |l| {
        let text = d_map();
        if l.label() != text {
            l.set_label(&text);
        }
        if t_map.borrow().is_none() {
            let (weak, d) = (l.downgrade(), d_map.clone());
            let id = glib::timeout_add_local(every, move || {
                let Some(label) = weak.upgrade() else { return glib::ControlFlow::Break };
                let text = d();
                if label.label() != text {
                    label.set_label(&text);
                }
                glib::ControlFlow::Continue
            });
            t_map.replace(Some(id));
        }
    });
    label.connect_unmap(move |_| {
        if let Some(id) = timer.take() {
            id.remove();
        }
    });
    label
}

// ---- the bird ----------------------------------------------------------------

/// Takes off, crosses out of sight, and lands back the other way round.
static FLIGHT: [[&str; 2]; 5] = [
    [" \\o/  ", "─~──~─"],
    ["  -o- ", "~─~─~─"],
    ["   \\o/", "─~─~─~"],
    ["    -o", "~─~─~─"],
    ["     \\", "──────"],
];
const SITTING: [[&str; 2]; 2] = [[" <o)_ ", "──┴┴──"], ["  <o)_", "───┴┴─"]];
const EMPTY_WIRE: [&str; 2] = ["      ", "──────"];
/// Volume raised to this (or more) is as good as a loud sound for the bird.
const LOUD: f64 = 0.7;

#[derive(Clone, Copy)]
enum Flight {
    Sitting,
    Leaving(usize),
    Away(Instant),
    Landing(usize),
}

/// The bird on a wire: it sways while music plays, and a notification, a click or
/// the volume turned up loud sends it off for half a minute.
/// Event-driven: 0 wakeups/s while sitting quietly without music, and a single
/// one-shot wake while away instead of polling every 160 ms.
pub fn bird(shell: &Shell) -> gtk::Widget {
    let label = gtk::Label::builder()
        .css_classes(["ii-toy", "ii-bird"])
        .justify(gtk::Justification::Left)
        .valign(gtk::Align::Center)
        .label(&format!("{}\n{}", SITTING[0][0], SITTING[0][1]))
        .build();
    let flight = Rc::new(Cell::new(Flight::Sitting));
    let music = Rc::new(Cell::new(false));
    let tick = Rc::new(Cell::new(0u32));
    let timer: Rc<std::cell::RefCell<Option<glib::SourceId>>> = Rc::default();

    let schedule: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let sched_weak = Rc::downgrade(&schedule);
    let step_fn: Rc<dyn Fn()> = Rc::new({
        let (lbl_weak, flight, music, tick, timer) =
            (label.downgrade(), flight.clone(), music.clone(), tick.clone(), timer.clone());
        move || {
            if let Some(id) = timer.take() {
                id.remove();
            }
            let Some(label) = lbl_weak.upgrade() else { return };
            if !label.is_mapped() {
                return;
            }
            let t = tick.get().wrapping_add(1);
            tick.set(t);
            let ([top, wire], next_wait) = match flight.get() {
                Flight::Sitting if music.get() => (SITTING[(t / 4 % 2) as usize], Some(Duration::from_millis(160))),
                Flight::Sitting => (SITTING[0], None),
                Flight::Leaving(i) => {
                    let wait = if i + 1 < FLIGHT.len() {
                        flight.set(Flight::Leaving(i + 1));
                        Duration::from_millis(160)
                    } else {
                        let away = Duration::from_secs_f64(glib::random_double_range(20.0, 40.0));
                        flight.set(Flight::Away(Instant::now() + away));
                        Duration::from_millis(160)
                    };
                    (FLIGHT[i], Some(wait))
                }
                Flight::Away(until) => {
                    let now = Instant::now();
                    if now >= until {
                        flight.set(Flight::Landing(0));
                        (EMPTY_WIRE, Some(Duration::from_millis(160)))
                    } else {
                        (EMPTY_WIRE, Some(until.saturating_duration_since(now)))
                    }
                }
                Flight::Landing(i) => {
                    let done = i + 1 >= FLIGHT.len();
                    flight.set(if done { Flight::Sitting } else { Flight::Landing(i + 1) });
                    let [top, _] = FLIGHT[FLIGHT.len() - 1 - i];
                    let wait = if done && !music.get() { None } else { Some(Duration::from_millis(160)) };
                    ([top, if !done { "──────" } else { "─~┴┴~─" }], wait)
                }
            };
            let text = format!("{top}\n{wire}");
            if label.label() != text {
                label.set_label(&text);
            }
            if let Some(delay) = next_wait
                && let Some(sched_cell) = sched_weak.upgrade()
            {
                let t_slot = timer.clone();
                let id = glib::timeout_add_local_once(delay, move || {
                    t_slot.take();
                    if let Some(f) = sched_cell.borrow().as_ref() {
                        f();
                    }
                });
                timer.replace(Some(id));
            }
        }
    });
    schedule.replace(Some(step_fn));

    let wake = {
        let schedule = schedule.clone();
        move || {
            if let Some(f) = schedule.borrow().as_ref() {
                f();
            }
        }
    };
    let w_map = wake.clone();
    label.connect_map(move |_| w_map());
    let t_unmap = timer.clone();
    label.connect_unmap(move |_| {
        if let Some(id) = t_unmap.take() {
            id.remove();
        }
    });

    let scare = {
        let (flight, wake) = (flight.clone(), wake.clone());
        move || {
            if matches!(flight.get(), Flight::Sitting) {
                flight.set(Flight::Leaving(0));
                wake();
            }
        }
    };
    let click = gtk::GestureClick::new();
    let s = scare.clone();
    click.connect_pressed(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        s();
    });
    label.add_controller(click);

    if let Some(service) = shell.get::<Notifications>() {
        let (weak, s) = (label.downgrade(), scare.clone());
        service.subscribe(move |e| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if matches!(e, Event::Added(_)) {
                s();
            }
            glib::ControlFlow::Continue
        });
    }
    if let Some(audio) = shell.get::<Audio>() {
        // None until the sink is known, so connecting to it is not "turned up".
        let loudness = |state: &crate::features::audio::pulse::AudioState| state.sink().map(|d| if d.mute { 0.0 } else { d.volume });
        let level = Cell::new(loudness(&audio.state()));
        let weak = label.downgrade();
        audio.connect_changed(move |state| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            let now = loudness(state);
            if let (Some(now), Some(before)) = (now, level.replace(now))
                && now >= LOUD
                && now > before + 0.005
            {
                scare();
            }
            glib::ControlFlow::Continue
        });
    }
    if let Some(media) = shell.get::<Media>() {
        let playing = |m: &Media| m.active().is_some_and(|p| p.status == PlayStatus::Playing);
        music.set(playing(&media));
        let weak = label.downgrade();
        media.connect_changed(move |m| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            let next = playing(m);
            if music.replace(next) != next {
                wake();
            }
            glib::ControlFlow::Continue
        });
    }

    let l = label.clone();
    follow_style(shell, &label, move |on| l.set_visible(on));
    label.upcast()
}

// ---- the weather -------------------------------------------------------------

/// Two frames of a weather code: WeatherBar's WMO code, day or night.
pub fn weather_frames(code: u8, is_day: bool) -> [[&'static str; 2]; 2] {
    match code {
        0 | 1 if is_day => [[" \\|/ ", "-(o)-"], [" /|\\ ", "=(o)="]],
        0 | 1 => [[" ) * ", ")  . "], [" )  .", ")  * "]],
        2 if is_day => [["\\ .-.", "-(___"], ["| .-.", "=(___"]],
        2 => [[" ).-.", ")(___"], ["*).-.", ")(___"]],
        45 | 48 => [["~-~-~", "-~-~-"], ["-~-~-", "~-~-~"]],
        51..=57 => [["(___)", ". . ."], ["(___)", " . . "]],
        61..=67 | 80..=82 => [["(___)", "' ' '"], ["(___)", " ' ' "]],
        71..=77 | 85 | 86 => [["(___)", "* . *"], ["(___)", ". * ."]],
        95..=99 => [["(___)", " /_/ "], ["(___)", "' ' '"]],
        _ => [[" .-. ", "(___)"], ["  .-.", " (__)"]],
    }
}

/// The sprite that stands in for the weather icon; `code` holds what to draw.
pub fn weather_sprite(code: Rc<Cell<Option<(u8, bool)>>>) -> gtk::Label {
    let tick = Cell::new(0u32);
    sprite("ii-weather-sprite", Duration::from_millis(700), move || {
        let t = tick.get().wrapping_add(1);
        tick.set(t);
        let Some((code, day)) = code.get() else { return String::new() };
        let frames = weather_frames(code, day);
        // Thunder flashes once in a while; the rest change every frame.
        let i = if (95..=99).contains(&code) { usize::from(!t.is_multiple_of(6)) } else { (t % 2) as usize };
        let [top, bottom] = frames[i];
        format!("{top}\n{bottom}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_keep_their_width() {
        for [top, bottom] in FLIGHT.iter().chain(&SITTING).chain([&EMPTY_WIRE]) {
            assert_eq!((top.chars().count(), bottom.chars().count()), (6, 6), "{top:?} {bottom:?}");
        }
        for code in 0..=99 {
            for day in [true, false] {
                for [top, bottom] in weather_frames(code, day) {
                    assert_eq!((top.chars().count(), bottom.chars().count()), (5, 5), "{code} {top:?} {bottom:?}");
                }
            }
        }
    }
}
