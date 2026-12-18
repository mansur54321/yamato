//! Weather from Open-Meteo (no key needed): a service shared by the bar module and
//! the agenda panel's weather block.

mod landscape;
mod sky;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{Datelike, FixedOffset, Local, NaiveDate, Utc};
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
    utc_offset_seconds: Option<i32>,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
}

impl Forecast {
    fn today(&self) -> NaiveDate {
        self.utc_offset_seconds.and_then(FixedOffset::east_opt)
            .map_or_else(|| Local::now().date_naive(), |offset| Utc::now().with_timezone(&offset).date_naive())
    }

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
        0 if is_day => tc!("weather", "Clear"),
        0 => t!("Clear night"),
        1 => t!("Mostly clear"),
        2 => t!("Partly cloudy"),
        3 => t!("Overcast"),
        45 | 48 => t!("Fog"),
        51..=55 => t!("Drizzle"),
        56 | 57 => t!("Freezing drizzle"),
        61..=65 => t!("Rain"),
        66 | 67 => t!("Freezing rain"),
        71..=75 => t!("Snow"),
        77 => t!("Snow grains"),
        80..=82 => t!("Rain showers"),
        85 | 86 => t!("Snow showers"),
        95 => t!("Thunderstorm"),
        96..=99 => t!("Thunderstorm with hail"),
        _ => t!("No description"),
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
    utc_offset_seconds: Option<i32>,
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
        utc_offset_seconds: raw.utc_offset_seconds,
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
            let g = glyph(f.code);
            if glyph_label.label() != g {
                glyph_label.set_label(g);
            }
            let t = temperature(f.temp);
            if temp.label() != t {
                temp.set_label(&t);
            }
            let tip = format!(
                "{} · {}, {t}",
                service.name.borrow(),
                describe(f.code, f.is_day),
            );
            if button.tooltip_text().as_deref() != Some(tip.as_str()) {
                button.set_tooltip_text(Some(&tip));
            }
            set_class(&button, "stale", service.is_stale());
            button.set_visible(true);
            glib::ControlFlow::Continue
        }
    );
    render();
    service.connect_changed(render);
    button.upcast()
}

pub fn panel_block(shell: &Shell) -> gtk::Widget {
    forecast_block(shell, false)
}

pub(super) fn preview(shell: &Shell) -> gtk::Widget {
    forecast_block(shell, true)
}

fn forecast_block(shell: &Shell, preview: bool) -> gtk::Widget {
    let Some(service) = shell.get::<Weather>() else { return util::placeholder("weather"); };
    let block = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true)
        .css_classes(["weather-block"]).build();
    let sky = sky::Sky::new();
    let hero = gtk::Overlay::builder().css_classes(["wx-hero"]).overflow(gtk::Overflow::Hidden).build();
    hero.add_overlay(&sky);
    let details = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["wx-details"]).build();
    hero.add_overlay(&details);
    hero.set_measure_overlay(&details, true);
    let refresh = gtk::Button::builder().child(&util::icon("refresh"))
        .css_classes(["wx-refresh"]).tooltip_text(t!("Refresh forecast")).focus_on_click(false).build();
    util::set_pointer(&refresh);
    let api = service.clone();
    refresh.connect_clicked(move |_| api.refresh_if_older(Duration::ZERO));
    let city = gtk::Label::builder().css_classes(["wx-place"]).xalign(0.).hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(22).build();
    let head = gtk::Box::builder().spacing(8).build();
    head.append(&city);
    head.append(&refresh);
    details.append(&head);
    let temp = gtk::Label::builder().css_classes(["wx-temp"]).xalign(0.).build();
    let summary = gtk::Label::builder().css_classes(["wx-condition"]).xalign(0.)
        .ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(29).build();
    details.append(&temp);
    details.append(&summary);
    block.append(&hero);
    let readings = gtk::Box::builder().css_classes(["wx-readings"]).halign(gtk::Align::Center).build();
    let days = gtk::Box::builder().css_classes(["wx-days"]).homogeneous(true).build();
    block.append(&readings);
    block.append(&days);
    if preview {
        block.append(&sky.season_picker());
    }

    let (api, weak) = (Rc::downgrade(&service), block.downgrade());
    let render = move || {
        let (Some(service), Some(_)) = (api.upgrade(), weak.upgrade()) else { return glib::ControlFlow::Break };
        while let Some(child) = days.first_child() { days.remove(&child); }
        while let Some(child) = readings.first_child() { readings.remove(&child); }
        let name = service.name.borrow();
        city.set_label(&if service.is_stale() { t!("{} · cached", name) } else { name.clone() });
        let Some(f) = service.forecast() else {
            sky.set_visible(false);
            temp.set_label("—");
            summary.set_label(if service.is_stale() { t!("No connection. Refresh the forecast.") } else { t!("Loading forecast…") });
            readings.set_visible(false);
            days.set_visible(false);
            return glib::ControlFlow::Continue;
        };
        let today = f.today();
        let season = landscape::Season::at(today.month(), service.config.borrow().lat);
        sky.set_visible(true);
        sky.set_sky(f.code, f.is_day, season);
        temp.set_label(&temperature(f.temp));
        let description = describe(f.code, f.is_day);
        let text = match f.feels_like {
            Some(feels) => t!("{} · feels like {}", description, temperature(feels)),
            None => description.to_owned(),
        };
        summary.set_label(&text);
        summary.set_tooltip_text(Some(&text));
        let reading = |icon: &str, value: String, hint: &str| {
            let pair = gtk::Box::builder().spacing(4).tooltip_text(hint).build();
            pair.append(&util::icon(icon));
            pair.append(&gtk::Label::new(Some(&value)));
            readings.append(&pair);
        };
        if let Some(day) = f.day(today) {
            reading("thermostat", format!("{} / {}", temperature(day.min), temperature(day.max)), t!("Today's low and high"));
        }
        if let Some(hum) = f.humidity { reading("water_drop",format!("{hum}%"),t!("Humidity")); }
        if let Some(wind) = f.wind_kmh { reading("air", t!("{} km/h", format!("{wind:.0}")), t!("Wind")); }
        readings.set_visible(readings.first_child().is_some());
        for day in f.days.iter().filter(|d| d.date > today).take(FORECAST_DAYS) {
            days.append(&day_column(day));
        }
        days.set_visible(days.first_child().is_some());
        glib::ControlFlow::Continue
    };
    let render = Rc::new(render);
    let r_map = render.clone();
    block.connect_map(move |_| {
        r_map();
    });
    let (r_sub, block_w) = (render.clone(), block.downgrade());
    service.connect_changed(move || {
        let Some(block) = block_w.upgrade() else { return glib::ControlFlow::Break };
        if !block.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        r_sub()
    });
    render();
    block.upcast()
}

fn day_column(day: &Day) -> gtk::Box {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4)
        .tooltip_text(describe(day.code, true)).build();
    let line = gtk::Box::builder().spacing(7).halign(gtk::Align::Center).build();
    let symbol = match day.code {
        0 | 1 => "sunny", 2 => "partly_cloudy_day", 45 | 48 => "foggy",
        51..=67 | 80..=82 => "rainy", 71..=77 | 85 | 86 => "weather_snowy",
        95..=99 => "thunderstorm", _ => "cloud",
    };
    line.append(&util::icon(symbol));
    line.append(&gtk::Label::new(Some(dates::weekday_short(day.date))));
    column.append(&line);
    let temperatures = gtk::Box::builder().spacing(7).halign(gtk::Align::Center).build();
    temperatures.append(&gtk::Label::new(Some(&temperature(day.max))));
    temperatures.append(&gtk::Label::builder().label(temperature(day.min)).css_classes(["dim"]).build());
    column.append(&temperatures);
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
