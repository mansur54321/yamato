//! Date labels and month-grid arithmetic.

use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};

pub(in crate::features) const WEEK: [&str; 7] =
    ["Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота", "Воскресенье"];
pub(in crate::features) const MONTH: [&str; 12] = [
    "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря",
];
const MONTHS: [&str; 12] = [
    "Январь", "Февраль", "Март", "Апрель", "Май", "Июнь", "Июль", "Август", "Сентябрь", "Октябрь", "Ноябрь", "Декабрь",
];
const MONTHS_SHORT: [&str; 12] =
    ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];
pub(super) const WEEKDAYS_SHORT: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
fn month_index(day: NaiveDate) -> usize {
    day.month0() as usize
}

/// "Октябрь 2026"
pub fn month_title(day: NaiveDate) -> String {
    format!("{} {}", MONTHS[month_index(day)], day.year())
}

/// "22 октября"
pub fn long_date(day: NaiveDate) -> String {
    format!("{} {}", day.day(), MONTH[month_index(day)])
}

/// "22 окт"
pub fn short_date(day: NaiveDate) -> String {
    format!("{} {}", day.day(), MONTHS_SHORT[month_index(day)])
}

pub fn weekday(day: NaiveDate) -> &'static str {
    WEEK[day.weekday().num_days_from_monday() as usize]
}

pub fn weekday_short(day: NaiveDate) -> &'static str {
    WEEKDAYS_SHORT[day.weekday().num_days_from_monday() as usize]
}

/// "Сегодня", "Завтра" or "Пт, 24 окт".
pub fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        "Сегодня".into()
    } else if Some(day) == today.succ_opt() {
        "Завтра".into()
    } else {
        format!("{}, {}", weekday_short(day), short_date(day))
    }
}

/// Due label of an overdue task.
pub fn overdue_label(day: NaiveDate, today: NaiveDate) -> String {
    if Some(day) == today.pred_opt() { "вчера".into() } else { short_date(day) }
}

pub fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
}

pub fn last_of_month(day: NaiveDate) -> NaiveDate {
    add_months(first_of_month(day), 1).pred_opt().unwrap_or(day)
}

/// The Monday on or before the 1st: the first cell of a Monday-first month grid.
pub fn grid_start(month: NaiveDate) -> NaiveDate {
    let first = first_of_month(month);
    first - Days::new(u64::from(first.weekday().num_days_from_monday()))
}

pub const GRID_DAYS: u64 = 42;

/// Days from `from` (inclusive) to `to` (exclusive).
pub fn days(from: NaiveDate, to: NaiveDate) -> impl Iterator<Item = NaiveDate> {
    from.iter_days().take_while(move |d| *d < to)
}

/// Moves by whole months, clamping the day (31 Jan + 1 month = 28/29 Feb).
pub fn add_months(day: NaiveDate, months: i32) -> NaiveDate {
    let step = Months::new(months.unsigned_abs());
    let moved = if months >= 0 { day.checked_add_months(step) } else { day.checked_sub_months(step) };
    moved.unwrap_or(day)
}

/// Calendar days to fetch while `view` is shown: the whole grid, a week past the end
/// of the month (the list after a selected day) and always today's week ahead.
pub fn fetch_range(view: NaiveDate, today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let start = grid_start(view);
    let to = [start + Days::new(GRID_DAYS), last_of_month(view) + Days::new(8), today + Days::new(8)]
        .into_iter()
        .max()
        .unwrap_or(today);
    (start.min(today), to)
}

pub fn local_midnight(day: NaiveDate) -> DateTime<Local> {
    let midnight = day.and_time(NaiveTime::MIN);
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .unwrap_or_else(|| Utc.from_utc_datetime(&midnight).with_timezone(&Local))
}

/// RFC 3339 in UTC, as both APIs take it.
pub fn utc_stamp(at: DateTime<Local>) -> String {
    at.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn clock(at: DateTime<Local>) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// "сейчас", "через 25 мин" or "в 15:30", and whether it is less than 10 minutes away.
pub fn until_label(now: DateTime<Local>, at: DateTime<Local>) -> (String, bool) {
    let seconds = (at - now).num_seconds().max(0);
    let minutes = (seconds + 59) / 60;
    let label = match minutes {
        0 => "сейчас".to_owned(),
        1..60 => format!("через {minutes} мин"),
        _ => format!("в {}", clock(at)),
    };
    (label, minutes < 10)
}

/// "mm:ss" for a countdown; minutes may exceed 59.
pub fn countdown(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn labels() {
        let today = d(2026, 10, 22);
        assert_eq!(day_label(today, today), "Сегодня");
        assert_eq!(day_label(d(2026, 10, 23), today), "Завтра");
        assert_eq!(day_label(d(2026, 10, 24), today), "Сб, 24 окт");
        assert_eq!(day_label(d(2026, 10, 21), today), "Ср, 21 окт");
        assert_eq!(day_label(d(2027, 1, 1), d(2026, 12, 31)), "Завтра");
        assert_eq!(long_date(today), "22 октября");
        assert_eq!(month_title(d(2026, 5, 9)), "Май 2026");
        assert_eq!(short_date(d(2026, 5, 9)), "9 мая");
        assert_eq!(weekday(today), "Четверг");
        assert_eq!(overdue_label(d(2026, 10, 21), today), "вчера");
        assert_eq!(overdue_label(d(2026, 10, 2), today), "2 окт");
    }

    #[test]
    fn grid() {
        // 1 Oct 2026 is a Thursday; 1 Jun 2026 a Monday.
        assert_eq!(grid_start(d(2026, 10, 22)), d(2026, 9, 28));
        assert_eq!(grid_start(d(2026, 6, 15)), d(2026, 6, 1));
        assert_eq!(last_of_month(d(2028, 2, 3)), d(2028, 2, 29));
        assert_eq!(add_months(d(2026, 1, 31), 1), d(2026, 2, 28));
        assert_eq!(add_months(d(2026, 3, 31), -1), d(2026, 2, 28));
        assert_eq!(add_months(d(2026, 12, 15), 1), d(2027, 1, 15));
        assert_eq!(add_months(d(2026, 1, 15), -1), d(2025, 12, 15));
        assert_eq!(days(d(2026, 10, 30), d(2026, 11, 2)).collect::<Vec<_>>(), [d(2026, 10, 30), d(2026, 10, 31), d(2026, 11, 1)]);
    }

    #[test]
    fn range_covers_grid_and_next_week() {
        let today = d(2026, 10, 22);
        assert_eq!(fetch_range(today, today), (d(2026, 9, 28), d(2026, 11, 9)));
        // Browsing back keeps today's week; browsing forward starts at today.
        assert_eq!(fetch_range(d(2026, 8, 1), today), (d(2026, 7, 27), d(2026, 10, 30)));
        assert_eq!(fetch_range(d(2026, 12, 1), today).0, today);
        // March 2026 starts on a Sunday: its grid ends before 31 March + 8 days.
        assert_eq!(fetch_range(d(2026, 3, 1), d(2026, 3, 1)), (d(2026, 2, 23), d(2026, 4, 8)));
    }

    #[test]
    fn relative_times() {
        let now = Local.with_ymd_and_hms(2026, 10, 22, 14, 5, 0).unwrap();
        let at = |h, m, s| Local.with_ymd_and_hms(2026, 10, 22, h, m, s).unwrap();
        assert_eq!(until_label(now, at(14, 30, 0)), ("через 25 мин".into(), false));
        assert_eq!(until_label(now, at(14, 14, 0)), ("через 9 мин".into(), true));
        assert_eq!(until_label(now, at(14, 5, 0)), ("сейчас".into(), true));
        assert_eq!(until_label(now, at(14, 4, 30)), ("сейчас".into(), true));
        assert_eq!(until_label(now, at(15, 5, 0)), ("в 15:05".into(), false));
        assert_eq!(until_label(now, at(15, 4, 30)), ("в 15:04".into(), false));
    }

    #[test]
    fn countdowns() {
        assert_eq!(countdown(25 * 60), "25:00");
        assert_eq!(countdown(6), "00:06");
        assert_eq!(countdown(120 * 60 + 5), "120:05");
    }

    #[test]
    fn stamps() {
        let at = Utc.with_ymd_and_hms(2026, 10, 21, 19, 0, 0).unwrap().with_timezone(&Local);
        assert_eq!(utc_stamp(at), "2026-10-21T19:00:00Z");
        assert_eq!(local_midnight(d(2026, 10, 22)).date_naive(), d(2026, 10, 22));
    }
}
