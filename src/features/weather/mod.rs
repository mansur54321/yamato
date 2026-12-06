//! Weather from Open-Meteo (no key needed): a service shared by the bar module and
//! the agenda panel's weather block.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{Local, NaiveDate};
use gtk::{gdk, glib, prelude::*};
use serde::{Deserialize, Serialize};

use crate::app::Shell;
use crate::config;
use crate::features::agenda::dates;
use crate::features::agenda::net::{self, Failure, Poller, Warned};
use crate::features::agenda::widgets::set_class;
use crate::panel::{Panel, Placement};
use crate::util::{self, Subscribers};
use crate::widgets::Reveal;

/// Opening the panel fetches again when the forecast is older than this.
const PANEL_REFRESH_AGE: Duration = Duration::from_secs(600);

const EVERY: Duration = Duration::from_secs(20 * 60);
const CACHE: &str = "weather.json";
const FORECAST_DAYS: usize = 3;
/// ASCII: PixelMplus12 has no U+2212, and a fallback glyph smears the digits after it.
const MINUS: char = '-';

#[derive(Clone, Deserialize, PartialEq)]
#[serde(default)]
struct Config {
    lat: f64,
    lon: f64,
    name: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { lat: 35.6895, lon: 139.6917, name: "Tokyo".into() }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Day {
    pub date: NaiveDate,
    pub min: f64,
    pub max: f64,
    pub code: u8,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Forecast {
    pub temp: f64,
    #[serde(default)]
    pub feels_like: Option<f64>,
    #[serde(default)]
    pub humidity: Option<u8>,
    #[serde(default)]
    pub wind_kmh: Option<f64>,
    pub code: u8,
    pub is_day: bool,
    pub days: Vec<Day>,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
}

impl Forecast {
    fn day(&self, date: NaiveDate) -> Option<&Day> {
        self.days.iter().find(|d| d.date == date)
    }
}

/// WMO weather code → kanji.
pub fn glyph(code: u8) -> &'static str {
    match code {
        0 | 1 => "晴",
        2 | 3 => "曇",
        45 | 48 => "霧",
        51..=67 | 80..=82 => "雨",
        71..=77 | 85 | 86 => "雪",
        95..=99 => "雷",
        _ => "天",
    }
}

pub fn describe(code: u8, is_day: bool) -> &'static str {
    match code {
        0 if is_day => "clear",
        0 => "clear night",
        1 => "mostly clear",
        2 => "partly cloudy",
        3 => "overcast",
        45 | 48 => "fog",
        51..=55 => "drizzle",
        56 | 57 => "freezing drizzle",
        61..=65 => "rain",
        66 | 67 => "freezing rain",
        71..=75 => "snow",
        77 => "snow grains",
        80..=82 => "showers",
        85 | 86 => "snow showers",
        95 => "thunderstorm",
        96..=99 => "thunderstorm with hail",
        _ => "unknown weather",
    }
}

/// Whole degrees: "-7°", "0°", "12°".
pub fn temperature(t: f64) -> String {
    let degrees = t.round() as i64;
    if degrees < 0 { format!("{MINUS}{}°", -degrees) } else { format!("{degrees}°") }
}

#[derive(Deserialize)]
struct Raw {
    current: RawCurrent,
    daily: RawDaily,
}

#[derive(Deserialize)]
struct RawCurrent {
    temperature_2m: Option<f64>,
    apparent_temperature: Option<f64>,
    relative_humidity_2m: Option<f64>,
    wind_speed_10m: Option<f64>,
    weather_code: Option<f64>,
    is_day: Option<f64>,
}

#[derive(Deserialize)]
struct RawDaily {
    time: Vec<NaiveDate>,
    temperature_2m_max: Vec<Option<f64>>,
    temperature_2m_min: Vec<Option<f64>>,
    weather_code: Vec<Option<f64>>,
}

fn code(value: f64) -> u8 {
    value.clamp(0.0, 255.0) as u8
}

fn parse(raw: Raw) -> Result<Forecast, Failure> {
    let current = raw.current;
    let (Some(temp), Some(weather_code)) = (current.temperature_2m, current.weather_code) else {
        return Err("no current weather in the response".into());
    };
    let daily = raw.daily;
    let days = daily
        .time
        .iter()
        .zip(&daily.temperature_2m_min)
        .zip(&daily.temperature_2m_max)
        .zip(&daily.weather_code)
        .filter_map(|(((date, min), max), code_value)| {
            Some(Day { date: *date, min: (*min)?, max: (*max)?, code: code((*code_value)?) })
        })
        .collect();
    Ok(Forecast {
        temp,
        feels_like: current.apparent_temperature,
        humidity: current.relative_humidity_2m.map(|h| h.clamp(0.0, 100.0).round() as u8),
        wind_kmh: current.wind_speed_10m,
        code: code(weather_code),
        is_day: current.is_day.is_none_or(|d| d >= 0.5),
        days,
        lat: None,
        lon: None,
    })
}

enum Request {
    LoadCache,
    Fetch,
}

enum Reply {
    Cached(Option<Forecast>),
    Fetched(Result<Forecast, Failure>),
}

fn fetch(agent: &ureq::Agent, lat: f64, lon: f64) -> Result<Forecast, Failure> {
    // The location is the user's: it goes in the request only, never in a log line.
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day\
         &daily=temperature_2m_max,temperature_2m_min,weather_code&timezone=auto"
    );
    let raw: Raw = agent
        .get(url)
        .call()
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|e| net::describe(&e))?;
    let mut forecast = parse(raw)?;
    forecast.lat = Some(lat);
    forecast.lon = Some(lon);
    Ok(forecast)
}

fn worker(lat: f64, lon: f64) -> impl FnMut(Request) -> Reply + Send + 'static {
    let agent = net::agent();
    move |request| match request {
        Request::LoadCache => {
            let cached: Option<Forecast> = net::load_cache(CACHE);
            // Ignore cache saved for a different configured location.
            let valid = cached.filter(|f| {
                f.lat.is_none_or(|a| (a - lat).abs() < 0.05) && f.lon.is_none_or(|b| (b - lon).abs() < 0.05)
            });
            Reply::Cached(valid)
        }
        Request::Fetch => {
            let result = fetch(&agent, lat, lon);
            if let Ok(forecast) = &result {
                net::save_cache(CACHE, forecast);
            }
            Reply::Fetched(result)
        }
    }
}

pub struct Weather {
    name: RefCell<String>,
    /// The worker for the configured place; replaced when the place changes.
    requests: RefCell<async_channel::Sender<Request>>,
    config: RefCell<Config>,
    /// Bumped with every new worker: a reply from an older one is dropped.
    generation: Cell<u64>,
    forecast: RefCell<Option<Forecast>>,
    /// Cached data, or the last fetch failed.
    stale: Cell<bool>,
    poller: Rc<Poller>,
    warned: Warned,
    changed: Subscribers<()>,
}

impl Weather {
    fn new(config: Config) -> Rc<Self> {
        let weather = Rc::new_cyclic(|weak: &Weak<Weather>| {
            let w = weak.clone();
            let poller = Poller::new(EVERY, move || {
                if let Some(w) = w.upgrade() {
                    let _ = w.requests.borrow().try_send(Request::Fetch);
                }
            });
            Weather {
                name: RefCell::new(config.name.clone()),
                requests: RefCell::new(Self::worker_for(weak.clone(), &config, 0)),
                config: RefCell::new(config),
                generation: Cell::new(0),
                forecast: RefCell::new(None),
                stale: Cell::new(false),
                poller,
                warned: Warned::default(),
                changed: Subscribers::default(),
            }
        });
        let _ = weather.requests.borrow().try_send(Request::LoadCache);
        weather.poller.fetch_now();
        weather
    }

    fn worker_for(weak: Weak<Weather>, config: &Config, generation: u64) -> async_channel::Sender<Request> {
        net::spawn_worker("weather", worker(config.lat, config.lon), move |reply| {
            if let Some(weather) = weak.upgrade().filter(|w| w.generation.get() == generation) {
                weather.on_reply(reply);
            }
        })
    }

    /// `[weather]` changed: another place gets its own worker and a fetch now.
    fn configure(self: &Rc<Self>, config: Config) {
        if *self.config.borrow() == config {
            return;
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.name.replace(config.name.clone());
        self.requests.replace(Self::worker_for(Rc::downgrade(self), &config, generation));
        self.config.replace(config);
        self.forecast.replace(None);
        self.stale.set(false);
        self.changed.emit(&());
        let _ = self.requests.borrow().try_send(Request::LoadCache);
        self.poller.fetch_now();
    }

    fn on_reply(&self, reply: Reply) {
        match reply {
            Reply::Cached(cached) => {
                if self.forecast.borrow().is_some() || cached.is_none() {
                    return;
                }
                *self.forecast.borrow_mut() = cached;
                self.stale.set(true);
            }
            Reply::Fetched(Ok(forecast)) => {
                self.warned.ok("weather");
                *self.forecast.borrow_mut() = Some(forecast);
                self.stale.set(false);
                self.poller.done(true);
            }
            Reply::Fetched(Err(failure)) => {
                self.warned.fail("weather", &failure);
                self.stale.set(true);
                self.poller.done(false);
            }
        }
        self.changed.emit(&());
    }

    pub fn forecast(&self) -> Option<Forecast> {
        self.forecast.borrow().clone()
    }

    pub fn is_stale(&self) -> bool {
        self.stale.get()
    }

    pub fn connect_changed(&self, f: impl Fn() -> glib::ControlFlow + 'static) {
        self.changed.add(move |_| f());
    }

    /// Fetches unless the last attempt is younger than `age` (the agenda panel on open).
    pub fn refresh_if_older(&self, age: Duration) {
        self.poller.refresh_if_older(age);
    }

    fn status_line(&self) -> String {
        let state = if self.stale.get() { "stale" } else { "fresh" };
        match self.forecast.borrow().as_ref() {
            Some(f) => format!(
                "{}: {} {}, {} ({state})",
                self.name.borrow(),
                glyph(f.code),
                temperature(f.temp),
                describe(f.code, f.is_day)
            ),
            None if self.stale.get() => format!("{}: no data", self.name.borrow()),
            None => format!("{}: loading", self.name.borrow()),
        }
    }
}

pub fn init(shell: &Shell) {
    let weather = Weather::new(config::section::<Config>("weather"));
    shell.provide(weather.clone());
    let w = Rc::downgrade(&weather);
    config::connect_changed(move || match w.upgrade() {
        Some(w) => {
            w.configure(config::section::<Config>("weather"));
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    shell.register_command("weather", "[refresh]  current weather; refresh fetches now", move |_, args| {
        match args {
            [] => {}
            [verb] if verb == "refresh" => weather.poller.fetch_now(),
            _ => return Err("usage: weather [refresh]".into()),
        }
        Ok(weather.status_line())
    });
    shell.register_panel("weather", panel);
}

/// The weather module's panel: the same block the agenda shows, on its own, so the
/// module and the clock do not open one panel.
fn panel(shell: &Shell) -> Panel {
    let content = gtk::Box::builder().css_classes(["weather-panel"]).build();
    content.append(&panel_block(shell));
    let panel = Panel::new(shell, "weather", Placement::TopRight, Reveal::Down, &content);
    let shell = shell.clone();
    panel.connect_opened(move || {
        if let Some(weather) = shell.get::<Weather>() {
            weather.refresh_if_older(PANEL_REFRESH_AGE);
        }
    });
    panel
}

/// The bar module: glyph and temperature; a click opens the weather panel.
pub fn weather(shell: &Shell, _monitor: &gdk::Monitor) -> gtk::Widget {
    let Some(service) = shell.get::<Weather>() else {
        return crate::util::placeholder("weather");
    };
    let glyph_label = gtk::Label::builder().css_classes(["weather-glyph"]).build();
    let temp = gtk::Label::builder().css_classes(["weather-temp", "pixel"]).build();
    let row = gtk::Box::builder().css_classes(["weather-row"]).build();
    row.append(&glyph_label);
    row.append(&temp);
    let button = gtk::Button::builder()
        .css_classes(["module", "weather"])
        .child(&row)
        .visible(false)
        .build();
    shell.anchor_panel("weather", &button);
    util::set_pointer(&button);
    let s = shell.clone();
    util::on_press(&button, move || {
        if let Err(e) = s.toggle_panel("weather") {
            log::warn!("weather: {e}");
        }
    });
    let rclick = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let w_refresh = service.clone();
    rclick.connect_pressed(move |_, _, _, _| w_refresh.refresh_if_older(Duration::ZERO));
    button.add_controller(rclick);

    let render = glib::clone!(
        #[weak]
        button,
        #[weak]
        glyph_label,
        #[weak]
        temp,
        #[weak]
        service,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            let Some(f) = service.forecast() else {
                button.set_visible(false);
                return glib::ControlFlow::Continue;
            };
            glyph_label.set_label(glyph(f.code));
            temp.set_label(&temperature(f.temp));
            button.set_tooltip_text(Some(&format!(
                "{} · {}, {}",
                service.name.borrow(),
                describe(f.code, f.is_day),
                temperature(f.temp)
            )));
            set_class(&button, "stale", service.is_stale());
            button.set_visible(true);
            glib::ControlFlow::Continue
        }
    );
    render();
    service.connect_changed(render);
    button.upcast()
}

/// The agenda panel's weather: now, today's range and the next three days.
pub fn panel_block(shell: &Shell) -> gtk::Widget {
    let Some(service) = shell.get::<Weather>() else {
        return gtk::Box::builder().visible(false).build().upcast();
    };
    let title = gtk::Label::builder()
        .label("天気 · WEATHER")
        .css_classes(["section-title"])
        .hexpand(true)
        .xalign(0.0)
        .build();
    let refresh_btn = gtk::Button::builder()
        .child(&util::icon("refresh"))
        .css_classes(["icon-button"])
        .tooltip_text("Refresh weather")
        .focus_on_click(false)
        .build();
    util::set_pointer(&refresh_btn);
    let w_btn = service.clone();
    refresh_btn.connect_clicked(move |_| w_btn.refresh_if_older(Duration::ZERO));
    let head_row = gtk::Box::builder().build();
    head_row.append(&title);
    head_row.append(&refresh_btn);
    let big_glyph = gtk::Label::builder().css_classes(["weather-big-glyph", "display"]).build();
    let big_temp = gtk::Label::builder().css_classes(["weather-big-temp", "pixel"]).build();
    let summary = gtk::Label::builder().css_classes(["weather-summary"]).xalign(0.0).build();
    let range = gtk::Label::builder().css_classes(["weather-range", "dim"]).xalign(0.0).build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .build();
    text.append(&summary);
    text.append(&range);
    let now = gtk::Box::builder().css_classes(["weather-now"]).build();
    now.append(&big_glyph);
    now.append(&big_temp);
    now.append(&text);
    let days = gtk::Box::builder().css_classes(["weather-days"]).homogeneous(true).build();
    let note = gtk::Label::builder().css_classes(["dim"]).xalign(0.0).build();
    let block = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel-section", "weather-block"])
        .build();
    block.append(&head_row);
    block.append(&now);
    block.append(&days);
    block.append(&note);

    let render = glib::clone!(
        #[weak]
        block,
        #[weak]
        big_glyph,
        #[weak]
        big_temp,
        #[weak]
        summary,
        #[weak]
        range,
        #[weak]
        days,
        #[weak]
        now,
        #[weak]
        note,
        #[weak]
        service,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            while let Some(child) = days.first_child() {
                days.remove(&child);
            }
            set_class(&block, "stale", service.is_stale());
            let Some(f) = service.forecast() else {
                now.set_visible(false);
                note.set_label(if service.is_stale() { "No weather data" } else { "Loading…" });
                note.set_visible(true);
                return glib::ControlFlow::Continue;
            };
            note.set_visible(false);
            now.set_visible(true);
            big_glyph.set_label(glyph(f.code));
            big_temp.set_label(&temperature(f.temp));
            summary.set_label(&format!("{} · {}", service.name.borrow(), describe(f.code, f.is_day)));
            let today = Local::now().date_naive();
            let mut meta = Vec::new();
            if let Some(d) = f.day(today) {
                meta.push(format!("{} / {}", temperature(d.min), temperature(d.max)));
            }
            if let Some(feels) = f.feels_like {
                meta.push(format!("feels {}", temperature(feels)));
            }
            if let Some(hum) = f.humidity {
                meta.push(format!("{hum}%"));
            }
            if let Some(wind) = f.wind_kmh {
                meta.push(format!("{wind:.0} km/h"));
            }
            range.set_label(&meta.join(" · "));
            range.set_visible(!meta.is_empty());
            for day in f.days.iter().filter(|d| d.date > today).take(FORECAST_DAYS) {
                days.append(&day_column(day));
            }
            days.set_visible(days.first_child().is_some());
            glib::ControlFlow::Continue
        }
    );
    render();
    service.connect_changed(render);
    block.upcast()
}

fn day_column(day: &Day) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["weather-day"])
        .build();
    let name = gtk::Label::builder()
        .label(dates::weekday_short(day.date))
        .css_classes(["weather-day-name", "dim"])
        .build();
    let glyph_label = gtk::Label::builder()
        .label(glyph(day.code))
        .css_classes(["weather-day-glyph"])
        .tooltip_text(describe(day.code, true))
        .build();
    let temps = gtk::Label::builder()
        .label(format!("{} {}", temperature(day.max), temperature(day.min)))
        .css_classes(["weather-day-temp", "pixel"])
        .build();
    column.append(&name);
    column.append(&glyph_label);
    column.append(&temps);
    column
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wmo_codes_map_to_glyphs() {
        let cases = [
            (0, "晴"), (1, "晴"), (2, "曇"), (3, "曇"), (45, "霧"), (48, "霧"), (51, "雨"), (61, "雨"),
            (67, "雨"), (80, "雨"), (82, "雨"), (71, "雪"), (77, "雪"), (85, "雪"), (86, "雪"),
            (95, "雷"), (96, "雷"), (99, "雷"), (4, "天"), (83, "天"),
        ];
        for (code, want) in cases {
            assert_eq!(glyph(code), want, "code {code}");
        }
    }

    #[test]
    fn minus_sign() {
        assert_eq!(temperature(-7.3), "-7°");
        assert_eq!(temperature(-0.4), "0°");
        assert_eq!(temperature(0.4), "0°");
        assert_eq!(temperature(12.6), "13°");
        assert_eq!(temperature(-12.5), "-13°");
        assert!(!temperature(-3.0).contains('\u{2212}'));
    }

    #[test]
    fn open_meteo_response() {
        let body = r#"{
            "latitude": 35.7, "longitude": 139.7, "timezone": "Asia/Tokyo",
            "current": {"time": "2026-10-22T14:00", "interval": 900, "temperature_2m": -2.4, "weather_code": 3, "is_day": 1},
            "daily": {
                "time": ["2026-10-22", "2026-10-23", "2026-10-24"],
                "temperature_2m_max": [1.2, null, -0.5],
                "temperature_2m_min": [-6.0, -8.1, -9.9],
                "weather_code": [3, 71, 0]
            }
        }"#;
        let f = parse(serde_json::from_str(body).unwrap()).unwrap();
        assert_eq!((f.temp, f.code, f.is_day), (-2.4, 3, true));
        let dates: Vec<_> = f.days.iter().map(|d| d.date.to_string()).collect();
        assert_eq!(dates, ["2026-10-22", "2026-10-24"]);
        assert_eq!(f.days[1].code, 0);
        let missing = r#"{"current": {"temperature_2m": null, "weather_code": 3}, "daily": {"time": [], "temperature_2m_max": [], "temperature_2m_min": [], "weather_code": []}}"#;
        assert!(parse(serde_json::from_str(missing).unwrap()).is_err());
    }
}
