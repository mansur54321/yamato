//! AFK update status on each bar. The root transaction is read-only from the shell.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime};

use chrono::{Local, TimeZone};
use gtk::{gio, glib, prelude::*};

use crate::util::{self, Subscribers};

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

/// Shared across all monitors: watches `~/.local/share/afk-update/status` with
/// inotify (`gio::FileMonitor`, 0 idle wakeups) and polls `journalctl` ONLY while
/// an update is actively running.
struct AfkService {
    status: RefCell<Status>,
    progress: RefCell<Progress>,
    mtime: Cell<Option<SystemTime>>,
    journal_busy: Cell<bool>,
    journal_timer: RefCell<Option<glib::SourceId>>,
    _monitor: RefCell<Option<gio::FileMonitor>>,
    changed: Subscribers<()>,
}

thread_local! {
    static AFK: RefCell<Weak<AfkService>> = const { RefCell::new(Weak::new()) };
}

impl AfkService {
    fn shared() -> Rc<Self> {
        AFK.with(|slot| {
            if let Some(svc) = slot.borrow().upgrade() {
                return svc;
            }
            let svc = Rc::new(Self {
                status: RefCell::default(),
                progress: RefCell::default(),
                mtime: Cell::new(None),
                journal_busy: Cell::new(false),
                journal_timer: RefCell::default(),
                _monitor: RefCell::default(),
                changed: Subscribers::default(),
            });
            *slot.borrow_mut() = Rc::downgrade(&svc);
            svc.reload_status();
            let dir = gio::File::for_path(data_file(""));
            if let Ok(mon) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
                let weak = Rc::downgrade(&svc);
                mon.connect_changed(move |_, file, other, _| {
                    let is_status = |f: &gio::File| f.basename().is_some_and(|n| n.as_os_str() == "status");
                    if !is_status(file) && !other.is_some_and(is_status) {
                        return;
                    }
                    if let Some(svc) = weak.upgrade() {
                        svc.reload_status();
                    }
                });
                svc._monitor.replace(Some(mon));
            }
            svc
        })
    }

    fn reload_status(self: &Rc<Self>) {
        let path = data_file("status");
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let status = std::fs::read_to_string(&path).map(|t| parse_status(&t)).unwrap_or_default();
        let prev = self.status.borrow().clone();
        if mtime == self.mtime.get() && status == prev {
            self.sync_journal_timer();
            return;
        }
        self.mtime.set(mtime);
        if status.state != "updating" || status.since != prev.since {
            self.progress.replace(Progress::default());
        }
        self.status.replace(status);
        self.sync_journal_timer();
        self.changed.emit(&());
    }

    fn sync_journal_timer(self: &Rc<Self>) {
        let updating = self.status.borrow().state == "updating";
        if updating {
            let since = self.status.borrow().since;
            if !self.journal_busy.get() {
                self.read_journal(since);
            }
            if self.journal_timer.borrow().is_none() {
                let weak = Rc::downgrade(self);
                let id = glib::timeout_add_local(PERIOD, move || {
                    let Some(svc) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if svc.status.borrow().state != "updating" {
                        svc.journal_timer.take();
                        return glib::ControlFlow::Break;
                    }
                    if !svc.journal_busy.get() {
                        let since = svc.status.borrow().since;
                        svc.read_journal(since);
                    }
                    glib::ControlFlow::Continue
                });
                self.journal_timer.replace(Some(id));
            }
        } else if let Some(id) = self.journal_timer.take() {
            id.remove();
        }
    }

    /// pacman's output of the current run, from the system journal.
    fn read_journal(self: &Rc<Self>, since: i64) {
        let start = format!("@{since}");
        let argv = ["journalctl", "-u", UNIT, "-o", "cat", "--no-pager", "--since", &start];
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        let proc = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) {
            Ok(p) => p,
            Err(e) => return log::debug!("afk: journalctl: {e}"),
        };
        self.journal_busy.set(true);
        let weak = Rc::downgrade(self);
        proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
            let Some(svc) = weak.upgrade() else { return };
            svc.journal_busy.set(false);
            if svc.status.borrow().since != since || svc.status.borrow().state != "updating" {
                return;
            }
            let out = result.ok().and_then(|(out, _)| out).map(|s| s.to_string()).unwrap_or_default();
            let progress = parse_progress(&out);
            if *svc.progress.borrow() != progress {
                svc.progress.replace(progress);
                svc.changed.emit(&());
            }
        });
    }
}

struct Island {
    svc: Rc<AfkService>,
    revealer: glib::WeakRef<gtk::Revealer>,
    button: glib::WeakRef<gtk::Button>,
    icon: glib::WeakRef<gtk::Label>,
    label: glib::WeakRef<gtk::Label>,
    popover: glib::WeakRef<gtk::Popover>,
    body: glib::WeakRef<gtk::Box>,
    /// `since` of the failure the user dismissed; a new run shows again.
    dismissed: Cell<i64>,
}

pub fn island(shell: &crate::app::Shell, monitor: &gtk::gdk::Monitor) -> gtk::Widget {
    let rail = shell.style().meta().rail;
    let roomy = monitor.geometry().width() >= 1880 && !rail;
    let icon = util::icon("sync");
    icon.add_css_class("ii-afk-icon");
    let label = gtk::Label::builder().css_classes(["ii-afk-label"]).visible(false).build();
    let row = gtk::Box::builder().spacing(5).halign(gtk::Align::Center).build();
    row.append(&icon);
    row.append(&label);
    let button = gtk::Button::builder().css_classes(["ii-afk"]).child(&row).valign(gtk::Align::Center).build();
    if roomy { button.add_css_class("wide"); }
    util::set_pointer(&button);
    let revealer = gtk::Revealer::builder()
        .transition_type(if rail { gtk::RevealerTransitionType::SlideDown } else { gtk::RevealerTransitionType::SlideLeft })
        .transition_duration(200)
        .child(&button)
        .build();

    if !data_file("").is_dir() {
        return revealer.upcast();
    }

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(300).build();
    let popover = super::popup(&button, &body);
    popover.add_css_class("update-info");
    if rail { popover.set_position(gtk::PositionType::Right); } else { popover.set_offset(0, 10); }
    let svc = AfkService::shared();
    let island = Rc::new(Island {
        svc: svc.clone(),
        revealer: revealer.downgrade(),
        button: button.downgrade(),
        icon: icon.downgrade(),
        label: label.downgrade(),
        popover: popover.downgrade(),
        body: body.downgrade(),
        dismissed: Cell::new(0),
    });
    let i = island.clone();
    button.connect_clicked(move |_| {
        i.rebuild();
        if let Some(p) = i.popover.upgrade() {
            p.popup();
        }
    });
    let b_clear = body.downgrade();
    popover.connect_closed(move |_| {
        if let Some(body) = b_clear.upgrade() {
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
        }
    });
    island.apply();

    let weak = Rc::downgrade(&island);
    svc.changed.add(move |_| {
        let Some(isl) = weak.upgrade() else { return glib::ControlFlow::Break };
        if isl.revealer.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        isl.apply();
        glib::ControlFlow::Continue
    });
    revealer.upcast()
}

impl Island {
    fn failed(&self) -> bool {
        let status = self.svc.status.borrow();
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
        let status = self.svc.status.borrow();
        let updating = status.state == "updating";
        let failed = self.failed();
        let visible = !status.state.is_empty();
        if revealer.reveals_child() != visible {
            revealer.set_reveal_child(visible);
        }
        for (class, on) in [("updating", updating), ("failed", failed)] {
            crate::features::power::set_class(&button, class, on);
        }
        let progress = self.svc.progress.borrow();
        let (symbol, summary) = match status.state.as_str() {
            "updating" if progress.total > 0 => ("sync", format!("Установлено {} из {}", progress.done, progress.total)),
            "updating" => ("sync", "Подготовка обновления…".into()),
            "failed" => ("sync_problem", "Обновление не завершено".into()),
            "done" => ("download_done", "Последнее обновление выполнено".into()),
            _ => ("system_update_alt", "Ожидание проверки".into()),
        };
        if icon.label() != symbol {
            icon.set_label(symbol);
        }
        let wide = button.has_css_class("wide");
        let show_count = wide && updating && progress.total > 0;
        if label.is_visible() != wide {
            label.set_visible(wide);
        }
        let label_text = if show_count {
            format!("{}%", (100 * progress.done / progress.total).min(100))
        } else {
            "AFK".into()
        };
        if label.label() != label_text {
            label.set_label(&label_text);
        }
        let hint = format!("AFK Update · {summary}");
        if button.tooltip_text().as_deref() != Some(hint.as_str()) {
            button.set_tooltip_text(Some(&hint));
            button.update_property(&[gtk::accessible::Property::Label(&hint)]);
        }
        if !visible {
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
        let status = self.svc.status.borrow().clone();
        let progress = self.svc.progress.borrow().clone();
        let failed = self.failed();

        let header = gtk::Box::builder().spacing(8).css_classes(["ii-popup-header"]).build();
        let symbol = match status.state.as_str() {
            "failed" => "sync_problem", "done" => "download_done", _ => "sync",
        };
        header.append(&util::icon(symbol));
        header.append(&gtk::Label::new(Some("AFK Update")));
        body.append(&header);
        let note = |text: &str, class: &str| {
            let label = gtk::Label::builder().label(text).wrap(true).xalign(0.0).css_classes([class]).build();
            body.append(&label);
            label
        };
        let at = Local.timestamp_opt(status.since, 0).single().map(|t| t.format("%d.%m %H:%M").to_string());
        let at = at.unwrap_or_default();
        if status.state == "failed" {
            note(&format!("{at} · не удалось обновить · пакетов: {}", status.pending), "dim");
            note(status.message.trim_start_matches(":: "), "ii-error").set_selectable(true);
        } else if status.state == "updating" {
            let fraction = if progress.total > 0 { f64::from(progress.done) / f64::from(progress.total) } else { 0.0 };
            let bar = gtk::ProgressBar::builder().fraction(fraction.min(1.0)).css_classes(["ii-afk-progress"]).build();
            body.append(&bar);
            let count = if progress.total > 0 { progress.total } else { status.pending };
            note(&format!("Запуск {at} · пакетов: {count}"), "dim");
            let current = if progress.current.is_empty() { "Загрузка и проверка пакетов…" } else { &progress.current };
            note(current, "dim");
        } else if status.state == "done" {
            note(&format!("Последнее обновление · {at}"), "dim");
            note(if status.message.is_empty() { "Готово" } else { &status.message }, "update-result");
        } else {
            note("Ожидание следующей проверки", "dim");
        }

        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).build();
        let log = gtk::Button::builder().label("Журнал").css_classes(["ii-afk-action"]).build();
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
            let dismiss = gtk::Button::builder().label("Снять отметку").css_classes(["ii-afk-action"]).build();
            let i = Rc::downgrade(self);
            dismiss.connect_clicked(move |_| {
                let Some(i) = i.upgrade() else { return };
                i.dismissed.set(i.svc.status.borrow().since);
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
