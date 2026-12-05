//! ii's DynamicIsland for the AFK updater (~/.local/bin/afk-update.sh): a pill
//! before the tray, shown while the unattended pacman upgrade runs or after one
//! failed. A press opens the details: progress read from the root unit's journal,
//! or the reason pacman gave. ii's pause and cancel are left out: pacman runs as
//! root in afk-pacman-update.service, and stopping it mid-transaction is unsafe.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime};

use chrono::{Local, TimeZone};
use gtk::{gio, glib, prelude::*};

use crate::util;

const UNIT: &str = "afk-pacman-update.service";
const PERIOD: Duration = Duration::from_secs(2);

fn data_file(name: &str) -> PathBuf {
    glib::home_dir().join(".local/share/afk-update").join(name)
}

/// The daemon's `status` file: key=value lines.
#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    state: String,
    since: i64,
    pending: u32,
    message: String,
}

fn parse_status(text: &str) -> Status {
    let mut status = Status::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "state" => status.state = value.into(),
            "since" => status.since = value.parse().unwrap_or(0),
            "pending" => status.pending = value.parse().unwrap_or(0),
            "message" => status.message = value.into(),
            _ => {}
        }
    }
    status
}

/// How far pacman got, from its output since the run started.
#[derive(Clone, Debug, Default, PartialEq)]
struct Progress {
    done: u32,
    total: u32,
    current: String,
}

fn parse_progress(journal: &str) -> Progress {
    let mut progress = Progress::default();
    for line in journal.lines() {
        if let Some(n) = line.strip_prefix("Packages (").and_then(|rest| rest.split_once(')')) {
            progress.total = n.0.parse().unwrap_or(0);
        }
        let step = ["upgrading ", "installing ", "reinstalling ", "downgrading ", "removing "]
            .iter()
            .any(|verb| line.starts_with(verb) && line.ends_with("..."));
        if step {
            progress.done += 1;
            progress.current = line.trim_end_matches('.').into();
        }
    }
    progress
}

struct Island {
    revealer: glib::WeakRef<gtk::Revealer>,
    button: glib::WeakRef<gtk::Button>,
    icon: glib::WeakRef<gtk::Label>,
    label: glib::WeakRef<gtk::Label>,
    popover: glib::WeakRef<gtk::Popover>,
    body: glib::WeakRef<gtk::Box>,
    status: RefCell<Status>,
    progress: RefCell<Progress>,
    mtime: Cell<Option<SystemTime>>,
    /// `since` of the failure the user dismissed; a new run shows again.
    dismissed: Cell<i64>,
    journal_busy: Cell<bool>,
}

pub fn island() -> gtk::Widget {
    let icon = util::icon("sync");
    icon.add_css_class("ii-afk-icon");
    let label = gtk::Label::builder().css_classes(["ii-afk-label"]).build();
    let row = gtk::Box::builder().spacing(5).build();
    row.append(&icon);
    row.append(&label);
    let button = gtk::Button::builder().css_classes(["ii-afk"]).child(&row).valign(gtk::Align::Center).build();
    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideLeft)
        .transition_duration(200)
        .child(&button)
        .build();

    if !data_file("").is_dir() {
        return revealer.upcast();
    }

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(300).build();
    let popover = gtk::Popover::builder().css_classes(["ii-popup"]).child(&body).has_arrow(false).build();
    popover.set_parent(&button);
    let island = Rc::new(Island {
        revealer: revealer.downgrade(),
        button: button.downgrade(),
        icon: icon.downgrade(),
        label: label.downgrade(),
        popover: popover.downgrade(),
        body: body.downgrade(),
        status: RefCell::default(),
        progress: RefCell::default(),
        mtime: Cell::new(None),
        dismissed: Cell::new(0),
        journal_busy: Cell::new(false),
    });
    let i = island.clone();
    button.connect_clicked(move |_| {
        i.rebuild();
        if let Some(p) = i.popover.upgrade() {
            p.popup();
        }
    });

    let weak = Rc::downgrade(&island);
    poll(&weak);
    glib::timeout_add_local(PERIOD, move || {
        let Some(isl) = weak.upgrade() else { return glib::ControlFlow::Break };
        if isl.revealer.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        poll(&weak);
        glib::ControlFlow::Continue
    });
    revealer.upcast()
}

fn poll(weak: &Weak<Island>) {
    let Some(island) = weak.upgrade() else { return };
    let path = data_file("status");
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if mtime != island.mtime.get() {
        island.mtime.set(mtime);
        let status = std::fs::read_to_string(&path).map(|t| parse_status(&t)).unwrap_or_default();
        if status.state != "updating" {
            island.progress.replace(Progress::default());
        }
        island.status.replace(status);
        island.apply();
    }
    if island.status.borrow().state == "updating" && !island.journal_busy.get() {
        read_journal(weak, island.status.borrow().since);
    }
}

/// pacman's output of the current run, from the system journal.
fn read_journal(weak: &Weak<Island>, since: i64) {
    let Some(island) = weak.upgrade() else { return };
    let since = format!("@{since}");
    let argv = ["journalctl", "-u", UNIT, "-o", "cat", "--no-pager", "--since", &since];
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let proc = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) {
        Ok(p) => p,
        Err(e) => return log::debug!("afk: journalctl: {e}"),
    };
    island.journal_busy.set(true);
    let weak = weak.clone();
    proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        let Some(island) = weak.upgrade() else { return };
        island.journal_busy.set(false);
        let out = result.ok().and_then(|(out, _)| out).map(|s| s.to_string()).unwrap_or_default();
        let progress = parse_progress(&out);
        if *island.progress.borrow() != progress {
            island.progress.replace(progress);
            island.apply();
        }
    });
}

impl Island {
    fn failed(&self) -> bool {
        let status = self.status.borrow();
        status.state == "failed" && status.since != self.dismissed.get()
    }

    fn apply(self: &Rc<Self>) {
        let (Some(revealer), Some(button), Some(icon), Some(label), Some(popover)) = (
            self.revealer.upgrade(),
            self.button.upgrade(),
            self.icon.upgrade(),
            self.label.upgrade(),
            self.popover.upgrade(),
        ) else {
            return;
        };
        let updating = self.status.borrow().state == "updating";
        let failed = self.failed();
        revealer.set_reveal_child(updating || failed);
        for (class, on) in [("updating", updating), ("failed", failed)] {
            if on { button.add_css_class(class) } else { button.remove_css_class(class) }
        }
        icon.set_label(if failed { "error" } else { "sync" });
        let progress = self.progress.borrow();
        let text = if failed {
            "Update failed".to_string()
        } else if progress.total > 0 {
            format!("Updating {}/{}", progress.done, progress.total)
        } else {
            "Updating…".to_string()
        };
        label.set_label(&text);
        drop(progress);
        if !updating && !failed {
            popover.popdown();
        } else if popover.is_visible() {
            self.rebuild();
        }
    }

    fn rebuild(self: &Rc<Self>) {
        let (Some(body), Some(popover)) = (self.body.upgrade(), self.popover.upgrade()) else { return };
        while let Some(child) = body.first_child() {
            body.remove(&child);
        }
        let status = self.status.borrow().clone();
        let progress = self.progress.borrow().clone();
        let failed = self.failed();

        let header = gtk::Box::builder().spacing(8).css_classes(["ii-popup-header"]).build();
        header.append(&util::icon(if failed { "error" } else { "sync" }));
        header.append(&gtk::Label::new(Some(if failed { "Update failed" } else { "System update" })));
        body.append(&header);
        let note = |text: &str, class: &str| {
            let label = gtk::Label::builder().label(text).wrap(true).xalign(0.0).css_classes([class]).build();
            body.append(&label);
            label
        };
        let at = Local.timestamp_opt(status.since, 0).single().map(|t| t.format("%d.%m %H:%M").to_string());
        let at = at.unwrap_or_default();
        if failed {
            note(&format!("{at} · {} packages pending", status.pending), "dim");
            note(status.message.trim_start_matches(":: "), "ii-error").set_selectable(true);
        } else {
            let fraction = if progress.total > 0 { f64::from(progress.done) / f64::from(progress.total) } else { 0.0 };
            let bar = gtk::ProgressBar::builder().fraction(fraction.min(1.0)).css_classes(["ii-afk-progress"]).build();
            body.append(&bar);
            let count = if progress.total > 0 { progress.total } else { status.pending };
            note(&format!("Started {at} · {count} packages"), "dim");
            let current = if progress.current.is_empty() { "Downloading and checking packages…" } else { &progress.current };
            note(current, "dim");
        }

        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).build();
        let log = gtk::Button::builder().label("Open log").css_classes(["ii-afk-action"]).build();
        let p = popover.downgrade();
        log.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            let path = data_file("update.log");
            util::spawn_argv(&["kitty", "-1", "less", "+G", &path.to_string_lossy()]);
        });
        buttons.append(&log);
        if failed {
            let dismiss = gtk::Button::builder().label("Dismiss").css_classes(["ii-afk-action"]).build();
            let i = Rc::downgrade(self);
            dismiss.connect_clicked(move |_| {
                let Some(i) = i.upgrade() else { return };
                i.dismissed.set(i.status.borrow().since);
                if let Some(p) = i.popover.upgrade() {
                    p.popdown();
                }
                i.apply();
            });
            buttons.append(&dismiss);
        }
        body.append(&buttons);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_from_daemon_file() {
        let status = parse_status(
            "state=failed\nsince=1795798336\npending=121\nmessage=:: nodejs-lts-krypton-24.22.3-2 and nodejs-26.13.1-3 are in conflict\n",
        );
        assert_eq!(status.state, "failed");
        assert_eq!(status.since, 1795798336);
        assert_eq!(status.pending, 121);
        assert_eq!(status.message, ":: nodejs-lts-krypton-24.22.3-2 and nodejs-26.13.1-3 are in conflict");
    }

    #[test]
    fn message_keeps_equals_signs() {
        assert_eq!(parse_status("message=a=b").message, "a=b");
    }

    #[test]
    fn progress_counts_package_steps() {
        let journal = "\
:: Starting full system upgrade...
Packages (3) a-1-1  b-2-1  c-3-1
Total Download Size:    1.00 MiB
(1/1) Removing linux initcpios...
upgrading a...
installing b...
  -> Running build hook: [base]
upgrading c...
(1/15) Reloading system bus configuration...
";
        let progress = parse_progress(journal);
        assert_eq!(progress, Progress { done: 3, total: 3, current: "upgrading c".into() });
    }
}
