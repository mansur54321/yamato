//! A small ASCII cat for styles with `cat = true`: it blinks, glances aside now
//! and then, sleeps from 01:00 to 06:00, startles at a notification, purrs when
//! clicked and jumps for joy when a task is closed. It lives on a shelf a little
//! wider than itself and walks along it to the active workspace (a column a
//! workspace, 1 at the left end), wandering off now and then.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{Local, Timelike};
use gtk::{gdk, glib, prelude::*};

use crate::app::Shell;
use crate::features::agenda::Agenda;
use crate::features::notifications::{Event, Notifications};

/// How long a startle or a purr lasts.
const MOOD: Duration = Duration::from_millis(2600);
const JOY: Duration = Duration::from_millis(3200);
/// The cat is nine columns wide; the shelf has this many more to walk.
const SHELF: usize = 6;

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Calm,
    Startled,
    Purring,
    Joy,
}

struct Cat {
    mood: Mood,
    since: Instant,
    /// Column on the shelf, where it is going and where its workspace is.
    at: usize,
    goal: usize,
    home: usize,
    steps: u32,
    wander: Instant,
}

impl Cat {
    fn feel(&mut self, mood: Mood) {
        (self.mood, self.since) = (mood, Instant::now());
    }
}

/// The cat in `wrap`, which is shown only while the style asks for the cat.
pub fn cat(shell: &Shell, monitor: &gdk::Monitor, wrap: impl FnOnce(&gtk::Widget) -> gtk::Box) -> gtk::Box {
    let face = gtk::Label::builder()
        .css_classes(["ii-cat"])
        .justify(gtk::Justification::Left)
        .build();
    let output = monitor.connector().map(|c| c.to_string()).unwrap_or_default();
    let home = move |s: &Shell| crate::features::paper::active_index(s, &output).map_or(0, |i| usize::from(i.max(1) - 1).min(SHELF));
    let at = home(shell);
    let state = Rc::new(RefCell::new(Cat {
        mood: Mood::Calm,
        since: Instant::now(),
        at,
        goal: at,
        home: at,
        steps: 0,
        wander: Instant::now() + wander_wait(true),
    }));

    let tick_fn = Rc::new({
        let (face, state) = (face.downgrade(), state.clone());
        move || {
            let Some(face) = face.upgrade() else { return glib::ControlFlow::Break };
            let now = Local::now();
            let text = step(&mut state.borrow_mut(), now);
            if face.label() != text {
                face.set_label(&text);
            }
            glib::ControlFlow::Continue
        }
    });
    tick_fn();
    // Run the 200ms timer only while mapped (0 wakeups when `cat = false`).
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let (t_map, f_map) = (timer.clone(), tick_fn.clone());
    face.connect_map(move |_| {
        f_map();
        if t_map.borrow().is_none() {
            let f = f_map.clone();
            let id = glib::timeout_add_local(Duration::from_millis(200), move || f());
            t_map.replace(Some(id));
        }
    });
    face.connect_unmap(move |_| {
        if let Some(id) = timer.take() {
            id.remove();
        }
    });

    let click = gtk::GestureClick::new();
    let st = state.clone();
    click.connect_pressed(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        st.borrow_mut().feel(Mood::Purring);
    });
    face.add_controller(click);

    if let Some(service) = shell.get::<Notifications>() {
        let (weak, st) = (face.downgrade(), state.clone());
        service.subscribe(move |e| {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if matches!(e, Event::Added(_)) {
                st.borrow_mut().feel(Mood::Startled);
            }
            glib::ControlFlow::Continue
        });
    }

    if let Some(agenda) = shell.get::<Agenda>() {
        let (weak, st, a) = (face.downgrade(), state.clone(), agenda.clone());
        // Counted from the first loaded list, so the start-up fetch is no reason for joy.
        let done = std::cell::Cell::new(agenda.has_tasks().then(|| agenda.completed()));
        agenda.connect_changed(move || {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if !a.has_tasks() {
                return glib::ControlFlow::Continue;
            }
            let now = a.completed();
            if done.replace(Some(now)).is_some_and(|before| now > before) {
                st.borrow_mut().feel(Mood::Joy);
            }
            glib::ControlFlow::Continue
        });
    }

    let (s, weak, st) = (shell.clone(), face.downgrade(), state.clone());
    shell.niri().subscribe(move |changed| {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        if changed.workspaces {
            let mut cat = st.borrow_mut();
            cat.home = home(&s);
            cat.goal = cat.home;
        }
        glib::ControlFlow::Continue
    });

    let wrapper = wrap(face.upcast_ref());
    wrapper.set_visible(shell.style().meta().cat);
    let (s, weak) = (shell.clone(), wrapper.downgrade());
    shell.style().connect_changed(move |_| {
        let Some(wrapper) = weak.upgrade() else { return glib::ControlFlow::Break };
        wrapper.set_visible(s.style().meta().cat);
        glib::ControlFlow::Continue
    });
    wrapper
}

/// A while at home before wandering off, a shorter one away before coming back.
fn wander_wait(home: bool) -> Duration {
    let (lo, hi) = if home { (60.0, 180.0) } else { (8.0, 20.0) };
    Duration::from_secs_f64(glib::random_double_range(lo, hi))
}

/// Advances the cat one tick (a column of walking at most) and draws the shelf.
fn step(cat: &mut Cat, now: chrono::DateTime<Local>) -> String {
    let asleep = (1..6).contains(&now.hour());
    let lasts = if cat.mood == Mood::Joy { JOY } else { MOOD };
    if cat.mood != Mood::Calm && cat.since.elapsed() >= lasts {
        cat.mood = Mood::Calm;
    }
    let mut walking = None;
    if cat.mood == Mood::Calm && !asleep {
        if cat.at != cat.goal {
            let right = cat.goal > cat.at;
            cat.at = if right { cat.at + 1 } else { cat.at - 1 };
            cat.steps += 1;
            walking = Some(right);
        } else if Instant::now() >= cat.wander {
            let at_home = cat.at == cat.home;
            cat.goal = if at_home { glib::random_int_range(0, SHELF as i32 + 1) as usize } else { cat.home };
            cat.wander = Instant::now() + wander_wait(!at_home);
        }
    }
    let [top, bottom] = frame(cat.mood, now, walking.map(|right| (right, cat.steps)));
    let (left, right) = (" ".repeat(cat.at), " ".repeat(SHELF - cat.at));
    format!("{left}{top}{right}\n{left}{bottom}{right}")
}

/// Two lines, always nine columns wide; `walking` is the direction and step count.
fn frame(mood: Mood, now: chrono::DateTime<Local>, walking: Option<(bool, u32)>) -> [String; 2] {
    let ms = now.timestamp_millis();
    let asleep = (1..6).contains(&now.hour());
    if let Some((right, steps)) = walking {
        let ears = if steps % 2 == 0 { "/\\_/\\" } else { "/\\-/\\" };
        let tail = if steps % 2 == 0 { "~" } else { "-" };
        return if right {
            [format!("  {ears}  "), format!("{tail}( >.> ) ")]
        } else {
            [format!(" {ears}   "), format!("( <.< ){tail} ")]
        };
    }
    let (ears, eyes, side) = match mood {
        Mood::Joy if ms / 400 % 2 == 0 => return ["\\( ^o^ )/".into(), "  /   \\  ".into()],
        Mood::Joy => ("/\\_/\\", "^o^", " *"),
        Mood::Startled => ("|\\_/|", "O.O", " !"),
        Mood::Purring => ("/\\_/\\", "^.^", " ~"),
        Mood::Calm if asleep => {
            let z = ["  ", " z", "zZ", "Z "][(ms / 900 % 4) as usize];
            return [format!(" /\\_/\\ {z}"), "( -.- )  ".into()];
        }
        Mood::Calm => {
            let eyes = if ms % 5300 < 160 {
                "-.-"
            } else {
                match ms % 37_000 {
                    0..1400 => "<.<",
                    1400..2800 => ">.>",
                    _ => "o.o",
                }
            };
            ("/\\_/\\", eyes, "  ")
        }
    };
    [format!(" {ears}   "), format!("( {eyes} ){side}")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat_at(at: usize, goal: usize) -> Cat {
        let far = Instant::now() + Duration::from_secs(3600);
        Cat { mood: Mood::Calm, since: Instant::now(), at, goal, home: goal, steps: 0, wander: far }
    }

    fn noon() -> chrono::DateTime<Local> {
        Local::now().with_hour(12).unwrap()
    }

    #[test]
    fn walks_a_column_a_tick_to_its_goal() {
        let mut cat = cat_at(0, 3);
        for _ in 0..5 {
            step(&mut cat, noon());
        }
        assert_eq!(cat.at, 3);
        cat.goal = 1;
        step(&mut cat, noon());
        assert_eq!(cat.at, 2);
    }

    #[test]
    fn the_shelf_keeps_its_width() {
        let width = 9 + SHELF;
        for mood in [Mood::Calm, Mood::Startled, Mood::Purring, Mood::Joy] {
            for at in 0..=SHELF {
                let mut cat = cat_at(at, if at == 0 { 1 } else { at - 1 });
                cat.feel(mood);
                for hour in [3, 12] {
                    let text = step(&mut cat, Local::now().with_hour(hour).unwrap());
                    for line in text.lines() {
                        assert_eq!(line.chars().count(), width, "{line:?}");
                    }
                }
            }
        }
    }
}
