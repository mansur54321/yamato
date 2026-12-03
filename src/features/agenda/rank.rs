//! The DMC style rank: tasks completed today earn D … SSS. The bar module shows the
//! letter, slams it in on every rank-up and turns into the Devil Trigger countdown.

use std::rc::Rc;

use gtk::{glib, prelude::*};
use serde::Deserialize;

use super::data::Agenda;
use super::dates;
use super::dt::{DT_GLYPH, DevilTrigger};
use super::widgets::{MotionBin, set_class};
use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::config;
use crate::util;

pub const LETTERS: [&str; 7] = ["D", "C", "B", "A", "S", "SS", "SSS"];
pub const WORDS: [&str; 7] = [
    "Dismal",
    "Crazy",
    "Badass",
    "Apocalyptic",
    "Savage!",
    "Sick Skills!!",
    "Smokin' Sexy Style!!!",
];
pub const CLASSES: [&str; 7] = ["rank-d", "rank-c", "rank-b", "rank-a", "rank-s", "rank-ss", "rank-sss"];
const DEFAULT_THRESHOLDS: [u32; 7] = [1, 2, 3, 4, 5, 6, 8];

#[derive(Deserialize)]
#[serde(default)]
struct Config {
    rank_thresholds: Vec<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Self { rank_thresholds: DEFAULT_THRESHOLDS.to_vec() }
    }
}

/// `[agenda] rank_thresholds`: completions needed for D, C, B, A, S, SS and SSS.
pub fn thresholds() -> Vec<u32> {
    let wanted = config::section::<Config>("agenda").rank_thresholds;
    if valid(&wanted) {
        return wanted;
    }
    log::warn!("config.toml [agenda] rank_thresholds: want 7 non-decreasing counts starting at 1 or more; using defaults");
    DEFAULT_THRESHOLDS.to_vec()
}

fn valid(thresholds: &[u32]) -> bool {
    thresholds.len() == LETTERS.len()
        && thresholds[0] >= 1
        && thresholds.windows(2).all(|pair| pair[0] <= pair[1])
}

/// The rank `count` completions earn: an index into `LETTERS`, `None` below D.
pub fn rank_for(count: usize, thresholds: &[u32]) -> Option<usize> {
    thresholds.iter().rposition(|&t| count >= t as usize)
}

pub fn set_rank_class(widget: &impl IsA<gtk::Widget>, rank: Option<usize>) {
    for (i, class) in CLASSES.iter().enumerate() {
        set_class(widget, class, rank == Some(i));
    }
}

pub fn module(shell: &Shell, agenda: &Rc<Agenda>, dt: &Rc<DevilTrigger>) -> gtk::Widget {
    let letter = gtk::Label::builder().css_classes(["rank-letter"]).build();
    let slam = MotionBin::new(&letter);
    let countdown = gtk::Label::builder()
        .css_classes(["rank-dt", "pixel"])
        .visible(false)
        .build();
    let row = gtk::Box::builder().css_classes(["rank-row"]).build();
    row.append(&slam);
    row.append(&countdown);
    let button = gtk::Button::builder()
        .css_classes(["module", "rank"])
        .child(&row)
        .visible(false)
        .build();
    let shell = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = shell.toggle_panel("agenda") {
            log::warn!("rank: {e}");
        }
    });

    let render = Rc::new(glib::clone!(
        #[weak]
        button,
        #[weak]
        letter,
        #[weak]
        countdown,
        #[weak]
        agenda,
        #[weak]
        dt,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            let rank = agenda.rank();
            let left = dt.seconds_left();
            set_rank_class(&button, rank);
            set_class(&button, "dt-active", left.is_some());
            letter.set_label(rank.map_or(DT_GLYPH, |r| LETTERS[r]));
            set_class(&letter, "rank-dt-glyph", rank.is_none());
            countdown.set_visible(left.is_some());
            let mut tip: Vec<String> = Vec::new();
            if let Some(r) = rank {
                tip.push(format!("{} · {} done", WORDS[r], agenda.completed()));
            }
            if let Some(left) = left {
                countdown.set_label(&dates::countdown(left));
                tip.push(format!("Devil Trigger · {}", dates::countdown(left)));
            }
            button.set_tooltip_text(Some(&tip.join("\n")));
            button.set_visible(rank.is_some() || left.is_some());
            glib::ControlFlow::Continue
        }
    ));
    render();
    let again = render.clone();
    agenda.connect_changed(move || again());
    dt.connect_changed(move || render());

    let scale = Anim::new(&slam, 1.0, Motion::Pop);
    scale.connect_update(glib::clone!(
        #[weak]
        slam,
        move |v| slam.set_scale(v as f32)
    ));
    let alive = button.downgrade();
    agenda.connect_rank_up(move |_| {
        if alive.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        scale.jump(1.8);
        scale.animate_to(1.0);
        glib::ControlFlow::Continue
    });
    button.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_map_to_ranks() {
        let t = DEFAULT_THRESHOLDS;
        let ranks: Vec<_> = (0..=9).map(|n| rank_for(n, &t).map(|r| LETTERS[r])).collect();
        assert_eq!(
            ranks,
            [None, Some("D"), Some("C"), Some("B"), Some("A"), Some("S"), Some("SS"), Some("SS"), Some("SSS"), Some("SSS")]
        );
        // Equal thresholds skip straight to the highest rank they share.
        assert_eq!(rank_for(2, &[1, 2, 2, 3, 3, 4, 4]), Some(2));
    }

    #[test]
    fn invalid_thresholds_are_rejected() {
        assert!(valid(&DEFAULT_THRESHOLDS));
        assert!(valid(&[1, 1, 1, 1, 1, 1, 1]));
        assert!(!valid(&[0, 1, 2, 3, 4, 5, 6]));
        assert!(!valid(&[1, 2, 3]));
        assert!(!valid(&[1, 2, 3, 5, 4, 6, 8]));
        assert!(!valid(&[]));
    }
}
