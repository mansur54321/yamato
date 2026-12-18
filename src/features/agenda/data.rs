//! The agenda service: Todoist tasks and Google Calendar events (fetched off the
//! main thread, cached, polled with backoff), today's completions and the style
//! rank they earn.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{DateTime, Days, Local, NaiveDate, Timelike};
use gtk::glib;

use super::clock::Ticker;
use super::flash::{self, Tone};
use super::google::{self, Event};
use super::net::{self, Poller, Warned};
use super::todoist::{self, Due, Task, When};
use super::{dates, rank};
use crate::app::Shell;
use crate::util::{self, Subscribers};

const TODOIST_EVERY: Duration = Duration::from_secs(5 * 60);
const GOOGLE_EVERY: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// Nothing received yet.
    Loading,
    Fresh,
    /// Cached data, or the last fetch failed.
    Stale,
    /// No token or credentials: the source is hidden.
    Off,
}

struct Source<T> {
    data: RefCell<Option<T>>,
    status: Cell<Status>,
    poller: Rc<Poller>,
    warned: Warned,
}

impl<T> Source<T> {
    fn new(poller: Rc<Poller>) -> Self {
        Self { data: RefCell::new(None), status: Cell::new(Status::Loading), poller, warned: Warned::default() }
    }

    fn failed(&self, name: &str, failure: &str) {
        self.warned.fail(name, failure);
        // Credentials exist (else the reply says so), even if they appeared since an Off.
        self.status.set(Status::Stale);
        self.poller.done(false);
    }
}

/// Told whether a task close went through.
type CloseDone = Box<dyn FnOnce(bool)>;

/// The next thing on the agenda, for the bar.
pub struct Next {
    pub glyph: &'static str,
    pub title: String,
    pub at: DateTime<Local>,
    pub stale: bool,
}

pub struct Agenda {
    shell: Shell,
    thresholds: RefCell<Vec<u32>>,
    today: Cell<NaiveDate>,
    todoist: Source<todoist::Snapshot>,
    google: Source<google::Snapshot>,
    todoist_tx: async_channel::Sender<todoist::Request>,
    google_tx: async_channel::Sender<google::Request>,
    /// Tasks closed from here that today's completions do not list yet.
    closed_here: RefCell<Vec<String>>,
    closing: RefCell<HashMap<String, CloseDone>>,
    /// The rank last announced; `None` until fresh data arrives, so a restart or a
    /// cache load never pops.
    baseline: Cell<Option<Option<usize>>>,
    /// The calendar days the Google fetch covers (end exclusive).
    range: Cell<(NaiveDate, NaiveDate)>,
    range_timer: RefCell<Option<glib::SourceId>>,
    fake: Cell<bool>,
    changed: Subscribers<()>,
    rank_up: Subscribers<usize>,
}

impl Agenda {
    pub fn new(shell: &Shell, ticker: &Ticker, thresholds: Vec<u32>) -> Rc<Self> {
        let today = Local::now().date_naive();
        let agenda = Rc::new_cyclic(|weak: &Weak<Agenda>| {
            let w = weak.clone();
            let todoist_tx = net::spawn_worker("agenda-todoist", todoist::worker(), move |reply| {
                if let Some(agenda) = w.upgrade() {
                    agenda.on_todoist(reply);
                }
            });
            let w = weak.clone();
            let google_tx = net::spawn_worker("agenda-google", google::worker(), move |reply| {
                if let Some(agenda) = w.upgrade() {
                    agenda.on_google(reply);
                }
            });
            let w = weak.clone();
            let todoist_poll = Poller::new(TODOIST_EVERY, move || {
                if let Some(agenda) = w.upgrade() {
                    let _ = agenda.todoist_tx.try_send(todoist::Request::Fetch(agenda.today.get()));
                }
            });
            let w = weak.clone();
            let google_poll = Poller::new(GOOGLE_EVERY, move || {
                if let Some(agenda) = w.upgrade() {
                    let (from, to) = agenda.range.get();
                    let _ = agenda.google_tx.try_send(google::Request::Fetch(from, to));
                }
            });
            Agenda {
                shell: shell.clone(),
                thresholds: RefCell::new(thresholds),
                today: Cell::new(today),
                todoist: Source::new(todoist_poll),
                google: Source::new(google_poll),
                todoist_tx,
                google_tx,
                closed_here: RefCell::default(),
                closing: RefCell::default(),
                baseline: Cell::new(None),
                range: Cell::new(dates::fetch_range(today, today)),
                range_timer: RefCell::new(None),
                fake: Cell::new(false),
                changed: Subscribers::default(),
                rank_up: Subscribers::default(),
            }
        });
        let _ = agenda.todoist_tx.try_send(todoist::Request::LoadCache);
        let _ = agenda.google_tx.try_send(google::Request::LoadCache);
        agenda.todoist.poller.fetch_now();
        agenda.google.poller.fetch_now();

        let weak = Rc::downgrade(&agenda);
        ticker.connect(move |now| {
            let Some(agenda) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            agenda.on_minute(now);
            glib::ControlFlow::Continue
        });
        agenda
    }

    fn on_minute(&self, now: &DateTime<Local>) {
        let day = now.date_naive();
        if self.today.replace(day) == day {
            return;
        }
        self.closed_here.borrow_mut().clear();
        self.range.set(dates::fetch_range(day, day));
        if !self.fake.get() {
            self.todoist.poller.fetch_now();
            self.google.poller.fetch_now();
        }
        self.update();
    }

    fn on_todoist(&self, reply: todoist::Reply) {
        let source = &self.todoist;
        match reply {
            todoist::Reply::Cached(cached) => {
                if source.data.borrow().is_none() && cached.is_some() && !self.fake.get() {
                    *source.data.borrow_mut() = cached;
                    source.status.set(Status::Stale);
                    self.update();
                }
            }
            todoist::Reply::Fetched(Ok(snapshot)) => {
                source.warned.ok("agenda: todoist");
                let mut changed = false;
                if !self.fake.get() {
                    let before_closed = self.closed_here.borrow().len();
                    self.closed_here.borrow_mut().retain(|id| !snapshot.done.contains(id));
                    changed |= self.closed_here.borrow().len() != before_closed;
                    let mut slot = source.data.borrow_mut();
                    if slot.as_ref() != Some(&snapshot) {
                        *slot = Some(snapshot);
                        changed = true;
                    }
                    changed |= source.status.replace(Status::Fresh) != Status::Fresh;
                }
                source.poller.done(true);
                if changed || self.baseline.get().is_none() {
                    self.update();
                }
            }
            todoist::Reply::Fetched(Err(failure)) => {
                source.failed("agenda: todoist", &failure);
                self.update();
            }
            todoist::Reply::Closed(id, result) => {
                let done = self.closing.borrow_mut().remove(&id);
                let ok = match result {
                    Ok(()) => {
                        log::info!("agenda: task closed");
                        self.task_closed(&id);
                        true
                    }
                    Err(failure) => {
                        source.warned.fail("agenda: todoist", &format!("close: {failure}"));
                        false
                    }
                };
                if let Some(done) = done {
                    done(ok);
                }
            }
            todoist::Reply::Added(Ok(())) => source.poller.fetch_now(),
            todoist::Reply::Added(Err(failure)) => log::warn!("agenda: adding a task: {failure}"),
        }
    }

    fn on_google(&self, reply: google::Reply) {
        let source = &self.google;
        match reply {
            google::Reply::Cached(cached) => {
                if source.data.borrow().is_none() && cached.is_some() && !self.fake.get() {
                    *source.data.borrow_mut() = cached;
                    source.status.set(Status::Stale);
                    self.update();
                }
            }
            google::Reply::NoCredentials => {
                let changed = source.status.replace(Status::Off) != Status::Off;
                if changed {
                    log::warn!("agenda: not signed in to Google (`yamato google-login`); calendar hidden");
                }
                let had_data = !self.fake.get() && source.data.replace(None).is_some();
                source.poller.stop();
                if changed || had_data {
                    self.update();
                }
            }
            google::Reply::Fetched(Ok(snapshot)) => {
                source.warned.ok("agenda: google");
                let behind = !snapshot.covers(self.range.get());
                if !self.fake.get() {
                    *source.data.borrow_mut() = Some(snapshot);
                    source.status.set(Status::Fresh);
                }
                source.poller.done(true);
                // The month on view changed while this request was out.
                if behind && !self.fake.get() {
                    source.poller.fetch_now();
                }
                self.update();
            }
            google::Reply::Fetched(Err(failure)) => {
                source.failed("agenda: google", &failure);
                self.update();
            }
        }
    }

    /// Notifies listeners, then announces a higher rank once data is fresh.
    fn update(&self) {
        self.changed.emit(&());
        if !self.fake.get() && self.todoist.status.get() != Status::Fresh {
            return;
        }
        let rank = self.rank();
        let before = self.baseline.replace(Some(rank));
        if let Some(before) = before
            && rank > before
            && let Some(rank) = rank
        {
            self.rank_up.emit(&rank);
            if rank == rank::LETTERS.len() - 1 {
                self.jackpot();
            }
        }
    }

    /// The first SSS of the day; remembered on disk so it happens once a day.
    fn jackpot(&self) {
        let name = if util::is_test() { "agenda-jackpot-test" } else { "agenda-jackpot" };
        let path = util::state_dir().join(name);
        let today = self.today.get().to_string();
        if std::fs::read_to_string(&path).is_ok_and(|day| day.trim() == today) {
            return;
        }
        if let Err(e) = util::write_atomic(&path, today.as_bytes()) {
            log::warn!("agenda: {}: {e}", path.display());
        }
        log::info!("agenda: JACKPOT");
        flash::show(&self.shell, Tone::Gold, Some("JACKPOT!"));
    }

    pub fn connect_changed(&self, f: impl Fn() -> glib::ControlFlow + 'static) {
        self.changed.add(move |_| f());
    }

    pub fn connect_rank_up(&self, f: impl Fn(usize) -> glib::ControlFlow + 'static) {
        self.rank_up.add(move |rank| f(*rank));
    }

    pub fn today(&self) -> NaiveDate {
        self.today.get()
    }

    pub fn todoist_status(&self) -> Status {
        if self.fake.get() { Status::Fresh } else { self.todoist.status.get() }
    }

    pub fn google_status(&self) -> Status {
        if self.fake.get() { Status::Fresh } else { self.google.status.get() }
    }

    /// Overdue and today's tasks (the local list has no dates), without those just
    /// closed here.
    pub fn tasks(&self) -> Vec<Task> {
        let today = self.today();
        self.all_tasks()
            .into_iter()
            .filter(|t| self.local_tasks() || t.when().is_some_and(|w| w.day() <= today))
            .collect()
    }

    /// Every active task, undated and later ones too, without those just closed here.
    pub fn all_tasks(&self) -> Vec<Task> {
        let closed = self.closed_here.borrow();
        self.todoist
            .data
            .borrow()
            .as_ref()
            .map(|s| s.tasks.iter().filter(|t| !closed.contains(&t.id)).cloned().collect())
            .unwrap_or_default()
    }

    /// The tasks are the local todo.json (no Todoist token).
    pub fn local_tasks(&self) -> bool {
        self.todoist.data.borrow().as_ref().is_some_and(|s| s.local)
    }

    /// A task due today: in Todoist with a token, else in the local list.
    pub fn add_task(&self, content: &str) {
        let content = content.trim();
        if content.is_empty() {
            return;
        }
        if util::is_test() && !self.local_tasks() {
            return log::info!("agenda: test mode, not sending POST {}/tasks", todoist::API);
        }
        let _ = self.todoist_tx.try_send(todoist::Request::Add(content.to_owned()));
    }

    pub fn has_tasks(&self) -> bool {
        self.todoist.data.borrow().is_some()
    }

    pub fn has_events(&self) -> bool {
        self.google.data.borrow().is_some()
    }

    /// Runs `f` over the cached events (empty when there are none).
    pub fn with_events<R>(&self, f: impl FnOnce(&[Event]) -> R) -> R {
        let data = self.google.data.borrow();
        f(data.as_ref().map_or(&[], |s| s.events.as_slice()))
    }

    /// Tasks completed today: Todoist's list plus closes it does not show yet.
    pub fn completed(&self) -> usize {
        let today = self.today.get();
        let data = self.todoist.data.borrow();
        let done: &[String] = data.as_ref().filter(|s| s.day == today).map_or(&[], |s| s.done.as_slice());
        done.len() + self.closed_here.borrow().iter().filter(|id| !done.contains(id)).count()
    }

    pub fn rank(&self) -> Option<usize> {
        rank::rank_for(self.completed(), &self.thresholds.borrow())
    }

    pub fn next_up(&self, now: DateTime<Local>) -> Option<Next> {
        let floor = now.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(now);
        let horizon = now + chrono::Duration::hours(3);
        let mut best: Option<Next> = None;
        let mut consider = |next: Next| {
            if best.as_ref().is_none_or(|b| next.at < b.at) {
                best = Some(next);
            }
        };
        let google_stale = self.google_status() == Status::Stale;
        self.with_events(|events| {
            for event in events {
                if let Some(at) = event.starts_at()
                    && at >= floor
                    && at <= horizon
                {
                    consider(Next { glyph: "予", title: event.title.clone(), at, stale: google_stale });
                }
            }
        });
        let todoist_stale = self.todoist_status() == Status::Stale;
        let today = self.today();
        let closed = self.closed_here.borrow();
        if let Some(snap) = self.todoist.data.borrow().as_ref() {
            for task in &snap.tasks {
                if closed.contains(&task.id) {
                    continue;
                }
                if let Some(When::At(at)) = task.when()
                    && (snap.local || at.date_naive() <= today)
                    && at.date_naive() == now.date_naive()
                    && at >= floor
                {
                    consider(Next { glyph: "務", title: task.content.clone(), at, stale: todoist_stale });
                }
            }
        }
        best
    }

    /// Fetches what is older than `age` (panels call this when they open).
    pub fn refresh_if_older(&self, age: Duration) {
        if self.fake.get() {
            return;
        }
        self.todoist.poller.refresh_if_older(age);
        if self.google.status.get() != Status::Off {
            self.google.poller.refresh_if_older(age);
        }
    }

    pub fn refresh(&self) {
        self.todoist.poller.fetch_now();
        self.google.poller.fetch_now();
    }

    /// `[agenda] rank_thresholds` changed: the rank is counted again.
    pub fn set_thresholds(&self, thresholds: Vec<u32>) {
        if *self.thresholds.borrow() != thresholds {
            self.thresholds.replace(thresholds);
            self.changed.emit(&());
        }
    }

    /// The panel shows `view`'s month: widen the fetch when the cache does not cover it.
    pub fn show_month(self: &Rc<Self>, view: NaiveDate) {
        let want = dates::fetch_range(view, self.today.get());
        self.range.set(want);
        // While Google fails, the backoff poll picks the new range up instead.
        if self.fake.get()
            || self.google.status.get() != Status::Fresh
            || self.google.data.borrow().as_ref().is_some_and(|s| s.covers(want))
        {
            return;
        }
        if let Some(pending) = self.range_timer.take() {
            pending.remove();
        }
        // Debounced: scrolling through months fetches only where it stops.
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(agenda) = weak.upgrade() {
                agenda.range_timer.take();
                agenda.google.poller.fetch_now();
            }
        });
        *self.range_timer.borrow_mut() = Some(id);
    }

    /// Completes a task. Test mode only logs a Todoist request and does the UI part.
    pub fn close_task(self: &Rc<Self>, id: &str, done: impl FnOnce(bool) + 'static) {
        if util::is_test() && !id.starts_with(todoist::LOCAL) {
            log::info!("agenda: test mode, not sending POST {}/tasks/{id}/close", todoist::API);
            let weak = Rc::downgrade(self);
            let id = id.to_owned();
            glib::idle_add_local_once(move || {
                if let Some(agenda) = weak.upgrade() {
                    agenda.task_closed(&id);
                }
                done(true);
            });
            return;
        }
        if self.closing.borrow().contains_key(id) {
            return;
        }
        self.closing.borrow_mut().insert(id.to_owned(), Box::new(done));
        let _ = self.todoist_tx.try_send(todoist::Request::Close(id.to_owned()));
    }

    fn task_closed(&self, id: &str) {
        {
            let mut closed = self.closed_here.borrow_mut();
            if !closed.iter().any(|c| c == id) {
                closed.push(id.to_owned());
            }
        }
        self.update();
    }

    pub fn status_line(&self) -> String {
        let name = |s: Status| format!("{s:?}").to_lowercase();
        let (tasks, active) = (self.tasks().len(), self.all_tasks().len());
        let events = self.with_events(<[Event]>::len);
        let rank = self.rank().map_or("-", |r| rank::LETTERS[r]);
        format!(
            "todoist: {}, {tasks} tasks today, {active} active, {} done today\ngoogle: {}, {events} events\nrank: {rank}{}",
            name(self.todoist_status()),
            self.completed(),
            name(self.google_status()),
            if self.fake.get() { "\nfake data" } else { "" },
        )
    }

    /// Synthetic tasks and events for screenshots in the nested session.
    pub fn load_fake(&self) {
        let now = Local::now();
        let today = self.today.get();
        let at = |minutes: i64| (now + chrono::Duration::minutes(minutes)).format("%Y-%m-%dT%H:%M:00").to_string();
        let task = |id: &str, content: &str, priority: u8, date: String| Task {
            id: id.into(),
            content: content.into(),
            priority,
            due: Some(Due { date }),
        };
        let mut tasks = vec![
            task("fake-1", "Overdue report", 4, (today - Days::new(2)).to_string()),
            task("fake-2", "Call the service centre", 3, at(8)),
            task("fake-3", "Sort out the mail", 2, today.to_string()),
            task("fake-4", "Buy groceries", 1, at(150)),
        ];
        todoist::sort(&mut tasks, today);
        let done = (1..=5).map(|i| format!("fake-done-{i}")).collect();
        *self.todoist.data.borrow_mut() = Some(todoist::Snapshot { day: today, tasks, done, local: false });

        let time = |days: u64, h: u32, m: u32| {
            google::EventTime::At(dates::local_midnight(today + Days::new(days)) + chrono::Duration::minutes(i64::from(h * 60 + m)))
        };
        let soon = now.with_second(0).unwrap_or(now) + chrono::Duration::minutes(25);
        let event = |title: &str, color: &str, start, end| Event { title: title.into(), color: color.into(), start, end, location: String::new(), description: String::new() };
        let day = |days: u64| google::EventTime::Day(today + Days::new(days));
        let mut events = vec![
            event("Team call", "#7986cb", google::EventTime::At(soon), google::EventTime::At(soon + chrono::Duration::hours(1))),
            event("Birthday", "#33b679", day(0), day(1)),
            event("Business trip", "#e67c73", day(2), day(5)),
            event("Dentist", "#f6bf26", time(3, 10, 0), time(3, 11, 0)),
            Event {
                location: "Building 2, room 214".into(),
                description: "Lecturer: Ivanova A. S.\nBring the lab report".into(),
                ..event("Computer networks", "#9e69af", time(1, 9, 0), time(1, 10, 30))
            },
            event("Cinema", "#7986cb", time(6, 18, 30), time(6, 21, 0)),
            event("Workout", "#33b679", time(6, 8, 0), time(6, 9, 0)),
            event("Stand-up", "#f6bf26", time(10, 9, 0), time(10, 9, 30)),
        ];
        google::sort(&mut events);
        let from = dates::first_of_month(today) - Days::new(7);
        *self.google.data.borrow_mut() =
            Some(google::Snapshot { from, to: dates::add_months(from, 3), events });

        self.fake.set(true);
        self.closed_here.borrow_mut().clear();
        self.baseline.set(None);
        self.update();
    }
}
