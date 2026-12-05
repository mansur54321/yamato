//! The month grid: Monday first, today marked, other months dimmed, event dots in
//! their calendars' colours. Arrows move the selected day, PageUp/PageDown and the
//! wheel change the month, Home jumps to today.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use chrono::{Datelike, Days, NaiveDate};
use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use super::dates;
use super::widgets::set_class;

const WEEKDAYS: [&str; 7] = ["月", "火", "水", "木", "金", "土", "日"];
const MAX_DOTS: usize = 3;
const DOT: f32 = 4.0;
const DOT_GAP: f32 = 3.0;
const DOT_BOTTOM: f32 = 3.0;

mod day_imp {
    use super::*;

    #[derive(Default)]
    pub struct CalDay {
        pub label: OnceCell<gtk::Label>,
        pub dots: RefCell<Vec<Option<gdk::RGBA>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CalDay {
        const NAME: &'static str = "YamatoAgendaCalDay";
        type Type = super::CalDay;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("calday");
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for CalDay {
        fn dispose(&self) {
            if let Some(label) = self.label.get() {
                label.unparent();
            }
        }
    }

    impl WidgetImpl for CalDay {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.parent_snapshot(snapshot);
            let dots = self.dots.borrow();
            if dots.is_empty() {
                return;
            }
            let obj = self.obj();
            let count = dots.len() as f32;
            let left = (obj.width() as f32 - count * DOT - (count - 1.0) * DOT_GAP) / 2.0;
            let top = obj.height() as f32 - DOT - DOT_BOTTOM;
            let fallback = obj.color();
            for (i, dot) in dots.iter().enumerate() {
                let rect = graphene::Rect::new(left + i as f32 * (DOT + DOT_GAP), top, DOT, DOT);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, DOT / 2.0));
                snapshot.append_color(&dot.unwrap_or(fallback), &rect);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    /// One day of the grid: its number and up to three dots in data colours (a dot
    /// without a colour uses the CSS `color`).
    pub struct CalDay(ObjectSubclass<day_imp::CalDay>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CalDay {
    fn new() -> Self {
        let obj: Self = glib::Object::new();
        let label = gtk::Label::builder().css_classes(["pixel"]).build();
        label.set_parent(&obj);
        let _ = obj.imp().label.set(label);
        obj
    }

    fn set_number(&self, day: u32) {
        if let Some(label) = self.imp().label.get() {
            label.set_label(&day.to_string());
        }
    }

    fn set_dots(&self, dots: Vec<Option<gdk::RGBA>>) {
        if *self.imp().dots.borrow() != dots {
            self.imp().dots.replace(dots);
            self.queue_draw();
        }
    }
}

pub struct Grid {
    grid: gtk::Grid,
    cells: Vec<CalDay>,
    today: Cell<NaiveDate>,
    /// The 1st of the month shown.
    view: Cell<NaiveDate>,
    selected: Cell<NaiveDate>,
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Grid {
    pub fn new(today: NaiveDate) -> Rc<Self> {
        let grid = gtk::Grid::builder()
            .css_classes(["agenda-grid"])
            .column_homogeneous(true)
            .focusable(true)
            .build();
        for (i, kanji) in WEEKDAYS.into_iter().enumerate() {
            let label = gtk::Label::builder().label(kanji).css_classes(["agenda-wd"]).build();
            match i {
                5 => label.add_css_class("agenda-sat"),
                6 => label.add_css_class("agenda-sun"),
                _ => {}
            }
            grid.attach(&label, i as i32, 0, 1, 1);
        }
        let cells: Vec<CalDay> = (0..dates::GRID_DAYS).map(|_| CalDay::new()).collect();
        for (i, cell) in cells.iter().enumerate() {
            grid.attach(cell, (i % 7) as i32, (i / 7) as i32 + 1, 1, 1);
        }
        let this = Rc::new(Grid {
            grid,
            cells,
            today: Cell::new(today),
            view: Cell::new(dates::first_of_month(today)),
            selected: Cell::new(today),
            changed: RefCell::new(None),
        });

        for (i, cell) in this.cells.iter().enumerate() {
            let click = gtk::GestureClick::new();
            let weak = Rc::downgrade(&this);
            click.connect_released(move |_, _, _, _| {
                if let Some(this) = weak.upgrade() {
                    this.grid.grab_focus();
                    this.select(this.first_cell() + Days::new(i as u64));
                }
            });
            cell.add_controller(click);
        }

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&this);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let day = this.selected.get();
            let target = match key {
                gdk::Key::Left | gdk::Key::KP_Left => day.pred_opt(),
                gdk::Key::Right | gdk::Key::KP_Right => day.succ_opt(),
                gdk::Key::Up | gdk::Key::KP_Up => day.checked_sub_days(Days::new(7)),
                gdk::Key::Down | gdk::Key::KP_Down => day.checked_add_days(Days::new(7)),
                gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Some(dates::add_months(day, -1)),
                gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Some(dates::add_months(day, 1)),
                gdk::Key::Home | gdk::Key::KP_Home => Some(this.today.get()),
                _ => return glib::Propagation::Proceed,
            };
            if let Some(target) = target {
                this.select(target);
            }
            glib::Propagation::Stop
        });
        this.grid.add_controller(keys);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let carry = Cell::new(0.0);
        let weak = Rc::downgrade(&this);
        scroll.connect_scroll(move |_, _, dy| {
            let (whole, rest) = crate::features::workspaces::notches(carry.get(), dy);
            carry.set(rest);
            if let Some(this) = weak.upgrade()
                && whole != 0
            {
                this.shift_month(whole.signum());
            }
            glib::Propagation::Stop
        });
        this.grid.add_controller(scroll);

        this.render();
        this
    }

    pub fn widget(&self) -> &gtk::Grid {
        &self.grid
    }

    /// The 1st of the month shown.
    pub fn view(&self) -> NaiveDate {
        self.view.get()
    }

    pub fn selected(&self) -> NaiveDate {
        self.selected.get()
    }

    /// Runs after the selection or the month changes (replaces any previous callback).
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.changed.replace(Some(Rc::new(f)));
    }

    pub fn focus(&self) {
        self.grid.grab_focus();
    }

    /// Back to today's month with today selected, quietly (the panel renders after).
    pub fn reset(&self, today: NaiveDate) {
        self.today.set(today);
        self.selected.set(today);
        self.view.set(dates::first_of_month(today));
        self.render();
    }

    pub fn set_today(&self, today: NaiveDate) {
        if self.today.replace(today) != today {
            self.mark();
        }
    }

    pub fn select(&self, day: NaiveDate) {
        let view = dates::first_of_month(day);
        self.selected.set(day);
        if self.view.replace(view) == view {
            self.mark();
        } else {
            self.render();
        }
        log::debug!("agenda: selected {day}");
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    pub fn shift_month(&self, months: i32) {
        self.select(dates::add_months(self.selected.get(), months));
    }

    /// Sets each day's dots from `dots` (at most `MAX_DOTS` are drawn).
    pub fn set_dots(&self, dots: impl Fn(NaiveDate) -> Vec<Option<gdk::RGBA>>) {
        let first = self.first_cell();
        for (day, cell) in first.iter_days().zip(&self.cells) {
            let mut list = dots(day);
            list.truncate(MAX_DOTS);
            cell.set_dots(list);
        }
    }

    fn first_cell(&self) -> NaiveDate {
        dates::grid_start(self.view.get())
    }

    fn render(&self) {
        let month = self.view.get().month();
        for (day, cell) in self.first_cell().iter_days().zip(&self.cells) {
            cell.set_number(day.day());
            set_class(cell, "agenda-other-month", day.month() != month);
        }
        self.mark();
    }

    fn mark(&self) {
        let (today, selected) = (self.today.get(), self.selected.get());
        for (day, cell) in self.first_cell().iter_days().zip(&self.cells) {
            set_class(cell, "agenda-today", day == today);
            set_class(cell, "selected", day == selected);
        }
    }
}
