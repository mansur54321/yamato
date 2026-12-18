//! The agenda panel under the clock: today and the rank, the month grid with the
//! weather under it, then the selected day's events and the week after it, and
//! today's tasks with a button to complete each.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use gtk::{glib, pango, prelude::*};

use super::clock::Ticker;
use super::data::{Agenda, Status};
use super::dates;
use super::google::{self, Event, EventTime, Span};
use super::grid::Grid;
use super::rank::{self, LETTERS, WORDS};
use super::todoist::{Task, When};
use super::widgets::{ColorMark, MotionBin, data_color, set_class};
use crate::anim::{Anim, Motion};
use crate::app::Shell;
use crate::features::weather::{self, Weather};
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

const REFRESH_AGE: Duration = Duration::from_secs(60);
/// The event list shows the selected day and the week after it.
const LIST_DAYS: u64 = 8;
const EVENTS_HEIGHT: i32 = 250;
const TASKS_HEIGHT: i32 = 170;
const LIST_WIDTH: i32 = 330;
/// How far a completed task slides out, in pixels.
const SLIDE: f64 = 48.0;
const PRIORITIES: [&str; 4] = ["agenda-p1", "agenda-p2", "agenda-p3", "agenda-p4"];

pub fn build(shell: &Shell, agenda: &Rc<Agenda>, ticker: &Ticker) -> Panel {
    let view = View::new(shell, agenda);
    let panel = Panel::new(shell, "agenda", Placement::TopCenter, Reveal::Down, &view.root);

    let shell = shell.clone();
    let opened = view.clone();
    panel.connect_opened(move || {
        let view = &opened;
        view.open.set(true);
        view.grid.reset(view.agenda.today());
        view.render(false);
        view.agenda.show_month(view.grid.view());
        view.agenda.refresh_if_older(REFRESH_AGE);
        if let Some(weather) = shell.get::<Weather>() {
            weather.refresh_if_older(REFRESH_AGE);
        }
        view.grid.focus();
    });
    let closed = view.clone();
    panel.connect_closed(move || closed.open.set(false));

    let weak = Rc::downgrade(&view);
    view.grid.connect_changed(move || {
        if let Some(view) = weak.upgrade() {
            view.render_header();
            view.render_month();
            view.render_events();
            view.agenda.show_month(view.grid.view());
        }
    });
    let weak = Rc::downgrade(&view);
    agenda.connect_changed(move || {
        let Some(view) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if view.open.get() {
            view.render(true);
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&view);
    agenda.connect_rank_up(move |_| {
        let Some(view) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if view.open.get() {
            view.rank_pop.jump(1.6);
            view.rank_pop.animate_to(1.0);
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&view);
    ticker.connect(move |_| {
        let Some(view) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if view.open.get() {
            view.grid.set_today(view.agenda.today());
            view.render_header();
            view.render_events();
            view.render_tasks(true);
        }
        glib::ControlFlow::Continue
    });
    panel
}

struct View {
    agenda: Rc<Agenda>,
    root: gtk::Box,
    open: Cell<bool>,
    kanji: gtk::Label,
    date: gtk::Label,
    weekday: gtk::Label,
    rank_box: gtk::Box,
    rank_letter: gtk::Label,
    rank_word: gtk::Label,
    rank_count: gtk::Label,
    rank_pop: Anim,
    month: gtk::Label,
    grid: Rc<Grid>,
    events_section: gtk::Box,
    events: gtk::Box,
    tasks_section: gtk::Box,
    tasks: Rc<TaskList>,
    add_task: gtk::Entry,
}

impl View {
    fn new(shell: &Shell, agenda: &Rc<Agenda>) -> Rc<Self> {
        let kanji = label(&["agenda-kanji", "display"]);
        let date = label(&["agenda-date", "display"]);
        let weekday = label(&["agenda-weekday", "dim"]);
        date.set_xalign(0.);
        weekday.set_xalign(0.);
        let day_text = vbox(&["agenda-day-text"]);
        day_text.set_valign(gtk::Align::Center);
        day_text.append(&date);
        day_text.append(&weekday);

        let rank_letter = label(&["agenda-rank-letter"]);
        let rank_bin = MotionBin::new(&rank_letter);
        let rank_word = label(&["agenda-rank-word", "display"]);
        rank_word.set_xalign(1.0);
        let rank_count = label(&["agenda-rank-count", "dim"]);
        rank_count.set_xalign(1.0);
        let rank_text = vbox(&["agenda-rank-text"]);
        rank_text.set_valign(gtk::Align::Center);
        rank_text.append(&rank_word);
        rank_text.append(&rank_count);
        let rank_box = hbox(&["agenda-rank"]);
        rank_box.set_hexpand(true);
        rank_box.set_halign(gtk::Align::End);
        rank_box.append(&rank_text);
        rank_box.append(&rank_bin);
        let rank_pop = Anim::new(&rank_bin, 1.0, Motion::Pop);
        rank_pop.connect_update(glib::clone!(
            #[weak]
            rank_bin,
            move |v| rank_bin.set_scale(v as f32)
        ));

        let header = hbox(&["agenda-header"]);
        header.append(&kanji);
        header.append(&day_text);
        header.append(&rank_box);
        let day = gtk::Button::builder().css_classes(["agenda-link"]).label(t!("My day")).build();
        util::set_pointer(&day);
        let s = shell.clone();
        day.connect_clicked(move |_| { let _ = s.open_panel("day"); });
        let refresh = gtk::Button::builder().child(&util::icon("refresh"))
            .css_classes(["icon-button"]).tooltip_text(t!("Refresh calendar and tasks")).build();
        let api = agenda.clone();
        refresh.connect_clicked(move |_| api.refresh());
        util::set_pointer(&refresh);
        day_text.set_hexpand(true);
        header.append(&day);
        let s = shell.clone();
        header.connect_map(move |_| day.set_visible(!s.on_bar("day")));
        header.append(&refresh);

        let grid = Grid::new(agenda.today());
        let month = label(&["agenda-month", "display"]);
        month.set_hexpand(true);
        month.set_xalign(0.0);
        // Keep the navigation buttons stationary between months.
        month.set_width_chars(14);
        let today_button = gtk::Button::builder()
            .label(t!("Today"))
            .css_classes(["agenda-today-button"])
            .build();
        let prev = nav_button("‹", t!("Previous month"));
        let next = nav_button("›", t!("Next month"));
        today_button.connect_clicked(glib::clone!(
            #[weak]
            grid,
            #[weak]
            agenda,
            move |_| grid.select(agenda.today())
        ));
        prev.connect_clicked(glib::clone!(
            #[weak]
            grid,
            move |_| grid.shift_month(-1)
        ));
        next.connect_clicked(glib::clone!(
            #[weak]
            grid,
            move |_| grid.shift_month(1)
        ));
        let nav = hbox(&["agenda-nav"]);
        nav.append(&month);
        nav.append(&today_button);
        nav.append(&prev);
        nav.append(&next);

        let left = vbox(&["agenda-left"]);
        left.append(&nav);
        left.append(grid.widget());
        left.append(&weather::panel_block(shell));

        let events = vbox(&["agenda-event-list"]);
        let events_section = section(t!("Events"), &events, EVENTS_HEIGHT, "agenda-events");
        let tasks = TaskList::new(agenda, grid.widget().upcast_ref());
        let tasks_section = section(t!("Tasks"), &tasks.root, TASKS_HEIGHT, "agenda-tasks");
        let add_task = gtk::Entry::builder()
            .placeholder_text(t!("Add a task  ·  Enter"))
            .css_classes(["agenda-add-task"])
            .visible(false)
            .build();
        add_task.connect_activate(glib::clone!(
            #[weak]
            agenda,
            move |entry| {
                agenda.add_task(&entry.text());
                entry.set_text("");
            }
        ));
        tasks_section.append(&add_task);
        let right = vbox(&["agenda-right"]);
        right.set_size_request(LIST_WIDTH, -1);
        let connect = gtk::Button::builder().css_classes(["agenda-connect"]).label(t!("Set up calendar"))
            .visible(agenda.google_status() == Status::Off).build();
        let s = shell.clone();
        connect.connect_clicked(move |_| crate::features::settings::topic(&s, t!("Calendar")));
        util::set_pointer(&connect);
        let (api, weak) = (Rc::downgrade(agenda), connect.downgrade());
        agenda.connect_changed(move || {
            let (Some(api), Some(connect)) = (api.upgrade(), weak.upgrade()) else { return glib::ControlFlow::Break };
            connect.set_visible(api.google_status() == Status::Off);
            glib::ControlFlow::Continue
        });
        right.append(&connect);
        right.append(&events_section);
        right.append(&tasks_section);

        let divider = gtk::Box::builder().css_classes(["separator"]).build();
        let body = hbox(&["agenda-body"]);
        body.append(&left);
        body.append(&divider);
        body.append(&right);

        let root = vbox(&["agenda-root"]);
        root.append(&header);
        root.append(&body);

        Rc::new(View {
            agenda: agenda.clone(),
            root,
            open: Cell::new(false),
            kanji,
            date,
            weekday,
            rank_box,
            rank_letter,
            rank_word,
            rank_count,
            rank_pop,
            month,
            grid,
            events_section,
            events,
            tasks_section,
            tasks,
            add_task,
        })
    }

    fn render(&self, animate: bool) {
        self.render_header();
        self.render_month();
        self.render_events();
        self.render_tasks(animate);
    }

    fn render_header(&self) {
        let selected = self.grid.selected();
        self.kanji.set_label(&format!("{:02}", selected.day()));
        self.date.set_label(dates::weekday(selected));
        self.weekday.set_label(&dates::month_title(selected));
        let rank = self.agenda.rank();
        rank::set_rank_class(&self.rank_box, rank);
        self.rank_box.set_visible(rank.is_some());
        if let Some(rank) = rank {
            self.rank_letter.set_label(LETTERS[rank]);
            self.rank_word.set_label(WORDS[rank]);
            self.rank_count.set_label(&t!("Completed {}", self.agenda.completed()));
        }
    }

    fn render_month(&self) {
        self.month.set_label(&dates::month_title(self.grid.view()));
        self.agenda.with_events(|events| {
            self.grid.set_dots(|day| {
                events
                    .iter()
                    .filter(|e| e.on(day).is_some())
                    .map(|e| data_color(&e.color))
                    .collect()
            });
        });
    }

    fn render_events(&self) {
        clear(&self.events);
        let status = self.agenda.google_status();
        self.events_section.set_visible(status != Status::Off);
        set_class(&self.events_section, "stale", status == Status::Stale);
        if !self.agenda.has_events() {
            let text = if status == Status::Loading { t!("Refreshing…") } else { t!("Calendar unavailable") };
            self.events.append(&note(text));
            return;
        }
        let today = self.agenda.today();
        let now = Local::now();
        let from = self.grid.selected();
        self.agenda.with_events(|events| {
            for (day, items) in google::by_day(events, from, from + Days::new(LIST_DAYS), from) {
                let title = label(&["agenda-day"]);
                title.set_label(&dates::day_label(day, today));
                title.set_xalign(0.0);
                set_class(&title, "accent", day == from);
                self.events.append(&title);
                if items.is_empty() {
                    self.events.append(&note(t!("No meetings")));
                }
                for (event, span) in items {
                    let past = day < today || (day == today && event.ended(now));
                    self.events.append(&event_row(event, span, day, past));
                }
            }
        });
    }

    fn render_tasks(&self, animate: bool) {
        let status = self.agenda.todoist_status();
        self.tasks_section.set_visible(status != Status::Off);
        set_class(&self.tasks_section, "stale", status == Status::Stale);
        self.add_task.set_visible(self.agenda.has_tasks());
        let tasks = self.agenda.all_tasks();
        let empty = match (self.agenda.has_tasks(), status) {
            (false, Status::Loading) => t!("Refreshing…"),
            (false, _) => t!("Tasks unavailable"),
            (true, _) => t!("The task list is empty"),
        };
        self.tasks.update(&tasks, self.agenda.today(), Local::now(), animate, empty);
    }
}

fn event_row(event: &Event, span: Span, day: NaiveDate, past: bool) -> gtk::Grid {
    let (time, timed) = match span {
        Span::AllDay => (t!("All day").to_owned(), false),
        Span::Starts(start) => match event.end {
            EventTime::At(end) if end.date_naive() == day && end > start => {
                // ASCII hyphen: the pixel font has no en dash, and a fallback glyph smears the rest.
                (format!("{}-{}", dates::clock(start), dates::clock(end)), true)
            }
            _ => (dates::clock(start), true),
        },
        Span::Until(end) => (t!("until {}", dates::clock(end)), true),
    };
    let mark = ColorMark::new(data_color(&event.color));
    mark.set_valign(gtk::Align::Center);
    let time = gtk::Label::builder()
        .label(time)
        .css_classes(["agenda-time", if timed { "pixel" } else { "dim" }])
        .xalign(0.0)
        .build();
    let title = gtk::Label::builder()
        .label(&event.title)
        .tooltip_text(&event.title)
        .css_classes(["agenda-event-title"])
        .xalign(0.0)
        .hexpand(true)
        .single_line_mode(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let row = gtk::Grid::builder().css_classes(["agenda-event"]).column_spacing(8).build();
    set_class(&row, "agenda-past", past);
    row.attach(&mark, 0, 0, 1, 1);
    row.attach(&time, 1, 0, 1, 1);
    row.attach(&title, 2, 0, 1, 1);
    let details: Vec<&str> = [event.location.as_str(), event.description.as_str()].into_iter().filter(|t| !t.is_empty()).collect();
    if details.is_empty() {
        return row;
    }
    // Under the title, a line each: where, and the first line of the description
    // (for classes, the room and the teacher). A click shows all of it, wrapped
    // and selectable. Both span the time column too, for room.
    let summary = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    for text in &details {
        summary.append(
            &gtk::Label::builder()
                .label(text.lines().next().unwrap_or_default())
                .css_classes(["agenda-event-details", "dim"])
                .xalign(0.0)
                .single_line_mode(true)
                .ellipsize(pango::EllipsizeMode::End)
                .build(),
        );
    }
    let full = gtk::Label::builder()
        .label(details.join("\n"))
        .css_classes(["agenda-event-details", "dim"])
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(40)
        .selectable(true)
        .visible(false)
        .build();
    row.attach(&summary, 1, 1, 2, 1);
    row.attach(&full, 1, 2, 2, 1);
    row.set_tooltip_text(Some(&format!("{}\n{}", event.title, details.join("\n"))));
    title.set_tooltip_text(None);
    row.set_cursor_from_name(Some("pointer"));
    let click = gtk::GestureClick::new();
    click.connect_released(move |_, _, _, _| {
        let open = !full.is_visible();
        full.set_visible(open);
        summary.set_visible(!open);
    });
    row.add_controller(click);
    row
}

/// Today's and overdue tasks. Rows are kept across updates (focus stays put); a row
/// whose task is gone slides out and is removed after.
struct TaskList {
    agenda: Rc<Agenda>,
    root: gtk::Box,
    note: gtk::Label,
    list: gtk::Box,
    rows: RefCell<Vec<Rc<TaskRow>>>,
    leaving: RefCell<Vec<Rc<TaskRow>>>,
    /// Takes focus when the focused row leaves and no row takes its place.
    fallback: gtk::Widget,
}

impl TaskList {
    fn new(agenda: &Rc<Agenda>, fallback: &gtk::Widget) -> Rc<Self> {
        let note = note("");
        let list = vbox(&["agenda-task-list"]);
        let root = vbox(&[]);
        root.append(&note);
        root.append(&list);
        Rc::new(TaskList {
            agenda: agenda.clone(),
            root,
            note,
            list,
            rows: RefCell::default(),
            leaving: RefCell::default(),
            fallback: fallback.clone(),
        })
    }

    fn update(self: &Rc<Self>, tasks: &[Task], today: NaiveDate, now: DateTime<Local>, animate: bool, empty: &str) {
        if !animate {
            for row in self.leaving.take() {
                self.list.remove(&row.bin);
            }
        }
        let mut old = self.rows.take();
        let focused = old.iter().position(|r| r.holds_focus());
        let mut rows = Vec::with_capacity(tasks.len());
        for task in tasks {
            let row = match old.iter().position(|r| r.id == task.id) {
                Some(i) => old.remove(i),
                None => TaskRow::new(&task.id, &self.agenda),
            };
            row.show(task, today, now);
            rows.push(row);
        }

        let wanted: Vec<gtk::Widget> = rows.iter().map(|r| r.bin.clone().upcast()).collect();
        let shown: Vec<gtk::Widget> = std::iter::successors(self.list.first_child(), |w| w.next_sibling())
            .filter(|w| !w.has_css_class("agenda-leaving"))
            .collect();
        if shown != wanted {
            let mut prev: Option<gtk::Widget> = None;
            for widget in &wanted {
                if widget.parent().is_some() {
                    self.list.reorder_child_after(widget, prev.as_ref());
                } else {
                    self.list.insert_child_after(widget, prev.as_ref());
                }
                prev = Some(widget.clone());
            }
        }

        // `old` now holds only the rows whose tasks are gone.
        let lost_focus = old.iter().any(|r| r.holds_focus());
        for row in old {
            self.leave(row, animate);
        }
        if lost_focus {
            // The next row itself takes the focus, not its ✓: a held or a second Enter
            // would close that task too. Tab goes on to the ✓.
            let index = focused.unwrap_or(0).min(rows.len().saturating_sub(1));
            match rows.get(index) {
                Some(row) => {
                    row.bin.set_focusable(true);
                    row.bin.grab_focus()
                }
                None => self.fallback.grab_focus(),
            };
        }
        self.note.set_label(empty);
        self.note.set_visible(rows.is_empty());
        self.rows.replace(rows);
    }

    fn leave(self: &Rc<Self>, row: Rc<TaskRow>, animate: bool) {
        row.leaving.set(true);
        row.bin.add_css_class("agenda-leaving");
        row.bin.set_can_target(false);
        row.done.set_focusable(false);
        if !animate {
            self.list.remove(&row.bin);
            return;
        }
        self.leaving.borrow_mut().push(row.clone());
        let weak = Rc::downgrade(self);
        let gone = Rc::downgrade(&row);
        row.dx.set_motion(Motion::Quick);
        row.dx.animate_to_then(SLIDE, move || {
            let (Some(list), Some(row)) = (weak.upgrade(), gone.upgrade()) else {
                return;
            };
            list.leaving.borrow_mut().retain(|r| !Rc::ptr_eq(r, &row));
            if row.bin.parent().is_some() {
                list.list.remove(&row.bin);
            }
        });
    }
}

struct TaskRow {
    id: String,
    bin: MotionBin,
    prio: gtk::Box,
    title: gtk::Label,
    due: gtk::Label,
    done: gtk::Button,
    dx: Anim,
    closing: Cell<bool>,
    leaving: Cell<bool>,
}

impl TaskRow {
    fn new(id: &str, agenda: &Rc<Agenda>) -> Rc<Self> {
        let prio = gtk::Box::builder()
            .css_classes(["agenda-prio"])
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .css_classes(["agenda-task-title"])
            .xalign(0.0)
            .hexpand(true)
            .single_line_mode(true)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let due = label(&["agenda-due"]);
        let done = gtk::Button::builder()
            .label("✓")
            .tooltip_text(t!("Complete"))
            .css_classes(["icon-button", "agenda-done", "mono"])
            .valign(gtk::Align::Center)
            .build();
        let row = hbox(&["row", "agenda-task"]);
        row.append(&prio);
        row.append(&title);
        row.append(&due);
        row.append(&done);
        let bin = MotionBin::new(&row);
        // Focusable only while `TaskList::update` parks the focus on it.
        let parked = gtk::EventControllerFocus::new();
        parked.connect_is_focus_notify(|parked| {
            if !parked.is_focus()
                && let Some(bin) = parked.widget()
            {
                bin.set_focusable(false);
            }
        });
        bin.add_controller(parked);
        let this = Rc::new(TaskRow {
            id: id.to_owned(),
            dx: Anim::new(&bin, 0.0, Motion::Quick).with_epsilon(0.5),
            bin,
            prio,
            title,
            due,
            done,
            closing: Cell::new(false),
            leaving: Cell::new(false),
        });

        let weak = Rc::downgrade(&this);
        this.dx.connect_update(move |dx| {
            if let Some(row) = weak.upgrade() {
                row.bin.set_dx(dx as f32);
                if row.leaving.get() {
                    row.bin.set_alpha(1.0 - (dx / SLIDE).clamp(0.0, 1.0) as f32);
                }
            }
        });
        let weak = Rc::downgrade(&this);
        let agenda = Rc::downgrade(agenda);
        this.done.connect_clicked(move |_| {
            let (Some(row), Some(agenda)) = (weak.upgrade(), agenda.upgrade()) else {
                return;
            };
            if row.leaving.get() || row.closing.replace(true) {
                return;
            }
            row.bin.add_css_class("agenda-closing");
            let weak = Rc::downgrade(&row);
            agenda.close_task(&row.id, move |ok| {
                if let Some(row) = weak.upgrade()
                    && !ok
                {
                    row.closing.set(false);
                    row.bin.remove_css_class("agenda-closing");
                    row.dx.set_motion(Motion::Pop);
                    row.dx.impulse(-600.0);
                }
            });
        });
        this
    }

    /// Focus on its ✓, or parked on the row by `TaskList::update`.
    fn holds_focus(&self) -> bool {
        self.done.is_focus() || self.bin.is_focus()
    }

    fn show(&self, task: &Task, today: NaiveDate, now: DateTime<Local>) {
        self.title.set_label(&task.content);
        self.title.set_tooltip_text(Some(&task.content));
        let level = usize::from(task.level());
        for (i, class) in PRIORITIES.iter().enumerate() {
            set_class(&self.prio, class, i + 1 == level);
        }
        let (text, late, timed) = match task.when() {
            Some(When::At(at)) if at.date_naive() < today => (dates::overdue_label(at.date_naive(), today), true, false),
            Some(When::At(at)) if at.date_naive() > today => (later_label(at.date_naive(), today), false, false),
            Some(When::At(at)) => (dates::clock(at), at < now, true),
            Some(When::Day(day)) if day < today => (dates::overdue_label(day, today), true, false),
            Some(When::Day(day)) if day > today => (later_label(day, today), false, false),
            _ => (String::new(), false, false),
        };
        self.due.set_label(&text);
        self.due.set_visible(!text.is_empty());
        set_class(&self.due, "urgent", late);
        set_class(&self.due, "pixel", timed);
    }
}

/// Due label of a task for a later day: "tomorrow" or "Nov 5".
pub(super) fn later_label(day: NaiveDate, today: NaiveDate) -> String {
    if Some(day) == today.succ_opt() { t!("tomorrow").into() } else { dates::short_date(day) }
}

fn section(title: &str, content: &impl IsA<gtk::Widget>, height: i32, class: &str) -> gtk::Box {
    let title = gtk::Label::builder()
        .label(title)
        .css_classes(["section-title"])
        .xalign(0.0)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(class == "agenda-tasks")
        .min_content_height(height)
        .max_content_height(height)
        .child(content)
        .build();
    let section = vbox(&["panel-section", class]);
    section.set_vexpand(class == "agenda-tasks");
    section.append(&title);
    section.append(&scroller);
    section
}

fn nav_button(glyph: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(glyph)
        .tooltip_text(tooltip)
        .css_classes(["icon-button", "agenda-nav-button"])
        .build()
}

fn note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["agenda-note", "dim"])
        .xalign(0.0)
        .build()
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().css_classes(classes).build()
}

fn hbox(classes: &[&str]) -> gtk::Box {
    gtk::Box::builder().css_classes(classes).build()
}

fn vbox(classes: &[&str]) -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(classes)
        .build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
