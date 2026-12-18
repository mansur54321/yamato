//! Google Calendar: events of the selected calendars in a date range, and new
//! events in the primary calendar. Credentials come from a service account's key
//! (for accounts under Advanced Protection, which refuses unverified sign-ins): it
//! sees the calendars shared with it, `[agenda] google_calendars`, and creates
//! events in the first. Else from yamato's own sign-in (`yamato google-login`), else
//! from other-google's token.json (read-only scope). The files are only ever read;
//! access tokens live in memory.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use gtk::glib;
use serde::{Deserialize, Serialize};

use super::dates;
use super::net::{self, Failure};

const API: &str = "https://www.googleapis.com/calendar/v3";
const CACHE: &str = "agenda-google.json";
const MAX_PAGES: usize = 5;
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
/// A service account's scope. Adding a shared calendar to its list takes the full one;
/// it still reaches only what was shared with it.
const SCOPE: &str = "https://www.googleapis.com/auth/calendar";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[cfg_attr(test, derive(Debug))]
pub enum EventTime {
    Day(NaiveDate),
    At(DateTime<Local>),
}

impl EventTime {
    fn first_day(self) -> NaiveDate {
        match self {
            EventTime::Day(day) => day,
            EventTime::At(at) => at.date_naive(),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct Event {
    pub title: String,
    /// The calendar's `backgroundColor`, drawn as data.
    pub color: String,
    pub start: EventTime,
    pub end: EventTime,
    /// Where, as typed in the event (for classes: building and room).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub location: String,
    /// The description as plain text (for classes: the teacher).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// What an event row shows for one of the days it covers.
#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Span {
    AllDay,
    Starts(DateTime<Local>),
    /// A timed event continuing from an earlier day.
    Until(DateTime<Local>),
}

impl Event {
    /// The last day the event covers (all-day ends are exclusive).
    fn last_day(&self) -> NaiveDate {
        let first = self.start.first_day();
        let last = match self.end {
            EventTime::Day(end) => end.pred_opt().unwrap_or(end),
            EventTime::At(end) => (end - chrono::Duration::nanoseconds(1)).date_naive(),
        };
        last.max(first)
    }

    pub fn on(&self, day: NaiveDate) -> Option<Span> {
        if day < self.start.first_day() || day > self.last_day() {
            return None;
        }
        Some(match (self.start, self.end) {
            (EventTime::At(start), _) if start.date_naive() == day => Span::Starts(start),
            (EventTime::At(_), EventTime::At(end)) if end.date_naive() == day => Span::Until(end),
            _ => Span::AllDay,
        })
    }

    /// A timed event's start, for "next up".
    pub fn starts_at(&self) -> Option<DateTime<Local>> {
        match self.start {
            EventTime::At(at) => Some(at),
            EventTime::Day(_) => None,
        }
    }

    /// Whether a timed event is over.
    pub fn ended(&self, now: DateTime<Local>) -> bool {
        matches!(self.end, EventTime::At(end) if end <= now)
    }
}

/// The agenda list: each day in `from..to` with the events covering it (all-day
/// ones first, then by time). Days without events are left out, except `keep`.
pub fn by_day(events: &[Event], from: NaiveDate, to: NaiveDate, keep: NaiveDate) -> Vec<(NaiveDate, Vec<(&Event, Span)>)> {
    dates::days(from, to)
        .filter_map(|day| {
            let mut items: Vec<(&Event, Span)> = events.iter().filter_map(|e| Some((e, e.on(day)?))).collect();
            items.sort_by_key(|(_, span)| match span {
                Span::AllDay => (0, None),
                Span::Until(at) => (1, Some(*at)),
                Span::Starts(at) => (2, Some(*at)),
            });
            (day == keep || !items.is_empty()).then_some((day, items))
        })
        .collect()
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Snapshot {
    pub from: NaiveDate,
    /// Exclusive.
    pub to: NaiveDate,
    pub events: Vec<Event>,
}

impl Snapshot {
    pub fn covers(&self, (from, to): (NaiveDate, NaiveDate)) -> bool {
        self.from <= from && to <= self.to
    }
}

pub enum Request {
    LoadCache,
    Fetch(NaiveDate, NaiveDate),
}

pub enum Reply {
    Cached(Option<Snapshot>),
    NoCredentials,
    Fetched(Result<Snapshot, Failure>),
}

#[derive(Deserialize)]
struct RawTime {
    date: Option<NaiveDate>,
    #[serde(rename = "dateTime")]
    date_time: Option<String>,
}

#[derive(Deserialize)]
struct RawEvent {
    #[serde(default)]
    status: String,
    summary: Option<String>,
    location: Option<String>,
    description: Option<String>,
    start: Option<RawTime>,
    end: Option<RawTime>,
}

fn parse_time(raw: &RawTime) -> Option<EventTime> {
    if let Some(at) = &raw.date_time {
        let at = DateTime::parse_from_rfc3339(at).ok()?;
        return Some(EventTime::At(at.with_timezone(&Local)));
    }
    raw.date.map(EventTime::Day)
}

fn parse_event(raw: RawEvent, color: &str) -> Option<Event> {
    if raw.status == "cancelled" {
        return None;
    }
    let start = parse_time(raw.start.as_ref()?)?;
    let end = raw.end.as_ref().and_then(parse_time).unwrap_or(start);
    let title = raw.summary.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Untitled".into());
    let location = raw.location.map(|l| l.trim().to_owned()).unwrap_or_default();
    let description = raw.description.as_deref().map(plain_text).unwrap_or_default();
    Some(Event { title, color: color.to_owned(), start, end, location, description })
}

/// Google keeps descriptions written in its web UI as HTML: line breaks become
/// newlines, tags go, the common entities are decoded and blank lines dropped.
fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = &rest[open..];
            break;
        };
        let tag = rest[open + 1..open + close].trim_start_matches('/').to_ascii_lowercase();
        if ["br", "p", "div", "li", "tr"].iter().any(|t| tag == *t || tag.starts_with(&format!("{t} ")) || tag.starts_with(&format!("{t}/"))) {
            text.push('\n');
        }
        rest = &rest[open + close + 1..];
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

pub fn sort(events: &mut [Event]) {
    events.sort_by_key(|e| (e.start.first_day(), matches!(e.start, EventTime::At(_)), e.start));
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct List<T> {
    #[serde(default)]
    items: Vec<T>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct Calendar {
    id: String,
    #[serde(rename = "backgroundColor", default)]
    background_color: String,
    #[serde(default)]
    selected: bool,
}

/// token.json as google-auth writes it (and `yamato google-login`). Never logged or printed.
#[derive(Deserialize, Serialize)]
pub(super) struct Credentials {
    pub token: Option<String>,
    pub expiry: Option<String>,
    pub refresh_token: String,
    pub token_uri: Option<String>,
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Deserialize)]
struct Refreshed {
    access_token: String,
    expires_in: Option<u64>,
}

/// Where `yamato google-login` keeps its token.
pub(super) fn token_path() -> PathBuf {
    crate::util::config_dir().join("google-token.json")
}

fn read_credentials() -> Option<Credentials> {
    [token_path(), glib::home_dir().join(".config/other-google/token.json")]
        .iter()
        .find_map(|path| serde_json::from_slice(&std::fs::read(path).ok()?).ok())
}

/// A service account's key as Google Cloud Console downloads it. Never logged or printed.
#[derive(Deserialize)]
struct ServiceKey {
    client_email: String,
    private_key: String,
    token_uri: Option<String>,
}

fn service_key_path() -> PathBuf {
    crate::util::config_dir().join("google-service-account.json")
}

enum Auth {
    Service(ServiceKey),
    User(Credentials),
}

fn read_auth() -> Option<Auth> {
    let key = std::fs::read(service_key_path()).ok().and_then(|text| serde_json::from_slice(&text).ok());
    key.map(Auth::Service).or_else(|| read_credentials().map(Auth::User))
}

fn base64url(bytes: &[u8]) -> String {
    glib::base64_encode(bytes).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// The signed JWT a service account trades for an access token.
fn assertion(key: &ServiceKey, token_uri: &str, now: i64) -> Result<String, Error> {
    let der: String = key
        .private_key
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let pair = ring::signature::RsaKeyPair::from_pkcs8(&glib::base64_decode(&der))
        .map_err(|_| Error::Message("the service account's private key is unreadable".into()))?;
    let header = base64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = serde_json::json!({
        "iss": key.client_email,
        "scope": SCOPE,
        "aud": token_uri,
        "iat": now,
        "exp": now + 3600,
    });
    let unsigned = format!("{header}.{}", base64url(claims.to_string().as_bytes()));
    let mut signature = vec![0; pair.public().modulus_len()];
    pair.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), unsigned.as_bytes(), &mut signature)
        .map_err(|_| Error::Message("signing with the service account's key failed".into()))?;
    Ok(format!("{unsigned}.{}", base64url(&signature)))
}

fn parse_expiry(expiry: &str) -> Option<DateTime<Utc>> {
    if let Ok(at) = DateTime::parse_from_rfc3339(expiry) {
        return Some(at.with_timezone(&Utc));
    }
    // google-auth writes naive UTC timestamps.
    NaiveDateTime::parse_from_str(expiry, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|n| n.and_utc())
}

enum Error {
    NoCredentials,
    Refresh(ureq::Error),
    Api(ureq::Error),
    Message(String),
}

struct Session {
    agent: ureq::Agent,
    access: Option<(String, Instant)>,
    /// `[agenda] google_calendars`, for a service account.
    calendars: Vec<String>,
    /// The service account's address while its key is in use.
    service: Option<String>,
}

impl Session {
    fn access_token(&mut self) -> Result<String, Error> {
        if let Some((token, until)) = &self.access
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let creds = match read_auth().ok_or(Error::NoCredentials)? {
            Auth::Service(key) => return self.service_token(key),
            Auth::User(creds) => creds,
        };
        self.service = None;
        let margin = chrono::Duration::seconds(60);
        if let (Some(token), Some(expiry)) = (&creds.token, creds.expiry.as_deref().and_then(parse_expiry))
            && let Ok(left) = (expiry - Utc::now() - margin).to_std()
        {
            self.access = Some((token.clone(), Instant::now() + left));
            return Ok(token.clone());
        }
        let uri = creds.token_uri.as_deref().unwrap_or(DEFAULT_TOKEN_URI);
        let refreshed: Refreshed = self
            .agent
            .post(uri)
            .send_form([
                ("client_id", creds.client_id.as_str()),
                ("client_secret", creds.client_secret.as_str()),
                ("refresh_token", creds.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .and_then(|mut r| r.body_mut().read_json())
            .map_err(Error::Refresh)?;
        Ok(self.keep(refreshed))
    }

    fn service_token(&mut self, key: ServiceKey) -> Result<String, Error> {
        let uri = key.token_uri.as_deref().unwrap_or(DEFAULT_TOKEN_URI);
        let jwt = assertion(&key, uri, Utc::now().timestamp())?;
        let granted: Refreshed = self
            .agent
            .post(uri)
            .send_form([("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", jwt.as_str())])
            .and_then(|mut r| r.body_mut().read_json())
            .map_err(|e| Error::Message(format!("service account key refused: {}", net::describe(&e))))?;
        self.service = Some(key.client_email);
        Ok(self.keep(granted))
    }

    fn keep(&mut self, granted: Refreshed) -> String {
        let lifetime = Duration::from_secs(granted.expires_in.unwrap_or(3600).saturating_sub(60));
        self.access = Some((granted.access_token.clone(), Instant::now() + lifetime));
        granted.access_token
    }

    fn get<T: serde::de::DeserializeOwned>(
        &mut self,
        url: &str,
        query: &[(&str, &str)],
        page: Option<&str>,
    ) -> Result<List<T>, Error> {
        let mut retried = false;
        loop {
            let token = self.access_token()?;
            let mut request = self.agent.get(url).header("Authorization", format!("Bearer {token}"));
            for (key, value) in query {
                request = request.query(*key, *value);
            }
            if let Some(page) = page {
                request = request.query("pageToken", page);
            }
            match request.call().and_then(|mut r| r.body_mut().read_json()) {
                Err(ureq::Error::StatusCode(401)) if !retried => {
                    self.access = None;
                    retried = true;
                }
                result => return result.map_err(Error::Api),
            }
        }
    }

    /// One authorized request, retried once with a fresh token after a 401.
    fn send<T>(&mut self, request: impl Fn(&ureq::Agent, &str) -> Result<T, ureq::Error>) -> Result<T, Error> {
        let mut retried = false;
        loop {
            let token = self.access_token()?;
            match request(&self.agent, &format!("Bearer {token}")) {
                Err(ureq::Error::StatusCode(401)) if !retried => {
                    self.access = None;
                    retried = true;
                }
                result => return result.map_err(Error::Api),
            }
        }
    }

    /// The selected calendars, or for a service account the configured ones.
    fn calendars(&mut self) -> Result<Vec<Calendar>, Error> {
        self.access_token()?;
        let Some(email) = self.service.clone() else {
            let all: Vec<Calendar> = self.list(&format!("{API}/users/me/calendarList"), &[])?;
            return Ok(all.into_iter().filter(|c| c.selected).collect());
        };
        if self.calendars.is_empty() {
            return Err(unconfigured(&email));
        }
        self.calendars.clone().iter().map(|id| self.shared(id, &email)).collect()
    }

    /// A calendar shared with the service account. Google leaves shared calendars out
    /// of its list, so the first use adds it there (which also gives its colour).
    fn shared(&mut self, id: &str, email: &str) -> Result<Calendar, Error> {
        let url = format!("{API}/users/me/calendarList/{}", net::encode_segment(id));
        match self.send(|agent, auth| agent.get(&url).header("Authorization", auth).call().and_then(|mut r| r.body_mut().read_json())) {
            Err(Error::Api(ureq::Error::StatusCode(404))) => {}
            result => return result,
        }
        let list = format!("{API}/users/me/calendarList");
        let body = serde_json::json!({ "id": id });
        self.send(|agent, auth| agent.post(&list).header("Authorization", auth).send_json(&body).and_then(|mut r| r.body_mut().read_json()))
            .map_err(|e| match e {
                Error::Api(ureq::Error::StatusCode(404)) => Error::Message(format!("{id} is not shared with {email}")),
                e => e,
            })
    }

    fn list<T: serde::de::DeserializeOwned>(&mut self, url: &str, query: &[(&str, &str)]) -> Result<Vec<T>, Error> {
        let mut all = Vec::new();
        let mut page: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let list: List<T> = self.get(url, query, page.as_deref())?;
            all.extend(list.items);
            page = list.next_page_token.filter(|p| !p.is_empty());
            if page.is_none() {
                break;
            }
        }
        Ok(all)
    }

    fn fetch(&mut self, from: NaiveDate, to: NaiveDate) -> Result<Snapshot, Error> {
        let calendars = self.calendars()?;
        let time_min = dates::utc_stamp(dates::local_midnight(from));
        let time_max = dates::utc_stamp(dates::local_midnight(to));
        let query = [
            ("singleEvents", "true"),
            ("orderBy", "startTime"),
            ("timeMin", time_min.as_str()),
            ("timeMax", time_max.as_str()),
            ("maxResults", "250"),
        ];
        let mut events = Vec::new();
        for calendar in &calendars {
            let url = format!("{API}/calendars/{}/events", net::encode_segment(&calendar.id));
            let raw: Vec<RawEvent> = self.list(&url, &query)?;
            events.extend(raw.into_iter().filter_map(|e| parse_event(e, &calendar.background_color)));
        }
        sort(&mut events);
        Ok(Snapshot { from, to, events })
    }
}

fn unconfigured(email: &str) -> Error {
    Error::Message(format!("share a calendar with {email} and list it in config.toml [agenda] google_calendars"))
}

fn failure(e: Error) -> Failure {
    match e {
        Error::Message(message) => message,
        Error::NoCredentials => "not signed in, run `yamato google-login`".into(),
        Error::Refresh(ureq::Error::StatusCode(400 | 401)) => "sign-in expired, run `yamato google-login`".into(),
        Error::Refresh(e) => format!("token refresh: {}", net::describe(&e)),
        Error::Api(ureq::Error::StatusCode(403)) => "no permission, run `yamato google-login`".into(),
        Error::Api(e) => net::describe(&e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    google_calendars: Vec<String>,
}

/// The worker loop body: owns the access token.
pub fn worker() -> impl FnMut(Request) -> Reply + Send + 'static {
    let calendars = crate::config::section::<Config>("agenda").google_calendars;
    let mut session = Session { agent: net::agent(), access: None, calendars, service: None };
    move |request| match request {
        Request::LoadCache => Reply::Cached(net::load_cache(CACHE)),
        Request::Fetch(from, to) => {
            // The list may have changed in config.toml since the last fetch.
            session.calendars = crate::config::section_fresh::<Config>("agenda").google_calendars;
            match session.fetch(from, to) {
                Ok(snapshot) => {
                    net::save_cache(CACHE, &snapshot);
                    Reply::Fetched(Ok(snapshot))
                }
                Err(Error::NoCredentials) => Reply::NoCredentials,
                Err(e) => Reply::Fetched(Err(failure(e))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Timelike};

    #[test]
    fn service_account_assertion() {
        // A throwaway key made for this test.
        let key = ServiceKey {
            client_email: "yamato@example.iam.gserviceaccount.com".into(),
            private_key: include_str!("testdata/service-key.pem").into(),
            token_uri: None,
        };
        let jwt = assertion(&key, DEFAULT_TOKEN_URI, 1_000).ok().unwrap();
        let (unsigned, signature) = jwt.rsplit_once('.').unwrap();
        let decode = |part: &str| {
            let mut b64 = part.replace('-', "+").replace('_', "/");
            b64.push_str(&"=".repeat((4 - b64.len() % 4) % 4));
            glib::base64_decode(&b64)
        };
        let der: String = key.private_key.lines().filter(|l| !l.starts_with("-----")).collect();
        let pair = ring::signature::RsaKeyPair::from_pkcs8(&glib::base64_decode(&der)).unwrap();
        let public = ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PKCS1_2048_8192_SHA256, pair.public().as_ref());
        assert!(public.verify(unsigned.as_bytes(), &decode(signature)).is_ok());
        let claims: serde_json::Value = serde_json::from_slice(&decode(unsigned.split('.').nth(1).unwrap())).unwrap();
        assert_eq!(claims["iss"], "yamato@example.iam.gserviceaccount.com");
        assert_eq!(claims["aud"], DEFAULT_TOKEN_URI);
        assert_eq!(claims["exp"], 4_600);
        assert_eq!(claims["scope"], SCOPE);
    }

    fn d(m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, day).unwrap()
    }

    fn raw(json: &str) -> RawEvent {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn all_day_events() {
        let e = parse_event(
            raw(r#"{"status":"confirmed","summary":"x","start":{"date":"2026-10-24"},"end":{"date":"2026-10-26"}}"#),
            "#9fe1e7",
        )
        .unwrap();
        assert_eq!((e.start, e.end), (EventTime::Day(d(10, 24)), EventTime::Day(d(10, 26))));
        assert_eq!(e.color, "#9fe1e7");
        assert_eq!(e.on(d(10, 23)), None);
        assert_eq!(e.on(d(10, 24)), Some(Span::AllDay));
        assert_eq!(e.on(d(10, 25)), Some(Span::AllDay));
        assert_eq!(e.on(d(10, 26)), None);
        assert_eq!(e.starts_at(), None);
    }

    #[test]
    fn class_details() {
        let e = parse_event(
            raw(r#"{"summary":"Networks","location":" Building 1, room 305 ","description":"Lecturer:<br>Ivanov I.&nbsp;I.<br/><br><b>Q&amp;A</b>",
                    "start":{"date":"2026-10-24"}}"#),
            "",
        )
        .unwrap();
        assert_eq!(e.location, "Building 1, room 305");
        assert_eq!(e.description, "Lecturer:\nIvanov I. I.\nQ&A");
        assert_eq!(plain_text("<p>one</p><p>two</p>"), "one\ntwo");
        assert_eq!(plain_text("a < b"), "a < b");
    }

    #[test]
    fn timed_events() {
        let e = parse_event(
            raw(r#"{"summary":"y","start":{"dateTime":"2026-10-22T09:30:00Z","timeZone":"UTC"},
                    "end":{"dateTime":"2026-10-22T10:00:00Z"}}"#),
            "",
        )
        .unwrap();
        let start = e.starts_at().unwrap();
        assert_eq!(start.with_timezone(&Utc).hour(), 9);
        assert_eq!(e.on(start.date_naive()), Some(Span::Starts(start)));

        let late = Local.with_ymd_and_hms(2026, 10, 22, 22, 0, 0).unwrap();
        let after = Local.with_ymd_and_hms(2026, 10, 24, 2, 0, 0).unwrap();
        let long = Event { title: String::new(), color: String::new(), start: EventTime::At(late), end: EventTime::At(after), location: String::new(), description: String::new() };
        assert_eq!(long.on(d(10, 22)), Some(Span::Starts(late)));
        assert_eq!(long.on(d(10, 23)), Some(Span::AllDay));
        assert_eq!(long.on(d(10, 24)), Some(Span::Until(after)));
        assert_eq!(long.on(d(10, 25)), None);

        let midnight = Local.with_ymd_and_hms(2026, 10, 23, 0, 0, 0).unwrap();
        let to_midnight = Event { end: EventTime::At(midnight), ..long };
        assert_eq!(to_midnight.on(d(10, 23)), None);
    }

    #[test]
    fn skipped_and_untitled() {
        assert!(parse_event(raw(r#"{"status":"cancelled","start":{"date":"2026-10-24"}}"#), "").is_none());
        assert!(parse_event(raw(r#"{"summary":"no start"}"#), "").is_none());
        let e = parse_event(raw(r#"{"start":{"date":"2026-10-24"},"end":{"date":"2026-10-25"}}"#), "").unwrap();
        assert_eq!(e.title, "Untitled");
        assert_eq!(e.on(d(10, 24)), Some(Span::AllDay));
    }

    #[test]
    fn grouped_by_day() {
        let at = |day, h| Local.with_ymd_and_hms(2026, 10, day, h, 0, 0).unwrap();
        let event = |title: &str, start, end| Event { title: title.into(), color: String::new(), start, end, location: String::new(), description: String::new() };
        let events = vec![
            event("trip", EventTime::Day(d(10, 23)), EventTime::Day(d(10, 25))),
            event("late", EventTime::At(at(22, 23)), EventTime::At(at(23, 1))),
            event("lunch", EventTime::At(at(23, 13)), EventTime::At(at(23, 14))),
            event("call", EventTime::At(at(23, 9)), EventTime::At(at(23, 10))),
            event("later", EventTime::At(at(29, 9)), EventTime::At(at(29, 10))),
        ];
        let groups = by_day(&events, d(10, 21), d(10, 29), d(10, 21));
        let summary: Vec<(NaiveDate, Vec<&str>)> =
            groups.iter().map(|(day, items)| (*day, items.iter().map(|(e, _)| e.title.as_str()).collect())).collect();
        assert_eq!(
            summary,
            [
                (d(10, 21), vec![]),
                (d(10, 22), vec!["late"]),
                (d(10, 23), vec!["trip", "late", "call", "lunch"]),
                (d(10, 24), vec!["trip"]),
            ]
        );
        assert_eq!(groups[2].1[1].1, Span::Until(at(23, 1)));
        assert!(events[1].ended(at(23, 1)));
        assert!(!events[1].ended(at(23, 0)));
        assert!(!events[0].ended(at(28, 0)));
    }

    #[test]
    fn calendar_list() {
        let list: List<Calendar> = serde_json::from_str(
            r##"{"items":[{"id":"a@example.com","backgroundColor":"#16a765","selected":true},{"id":"b"}],
                "nextPageToken":"t"}"##,
        )
        .unwrap();
        assert_eq!(list.items.iter().filter(|c| c.selected).count(), 1);
        assert_eq!(list.next_page_token.as_deref(), Some("t"));
    }

    #[test]
    fn ordering_and_expiry() {
        let at = |h| EventTime::At(Local.with_ymd_and_hms(2026, 10, 22, h, 0, 0).unwrap());
        let event = |start| Event { title: String::new(), color: String::new(), start, end: start, location: String::new(), description: String::new() };
        let mut events = vec![event(at(15)), event(EventTime::Day(d(10, 23))), event(EventTime::Day(d(10, 22))), event(at(9))];
        sort(&mut events);
        let starts: Vec<_> = events.iter().map(|e| e.start).collect();
        assert_eq!(starts, [EventTime::Day(d(10, 22)), at(9), at(15), EventTime::Day(d(10, 23))]);

        assert!(parse_expiry("2026-09-06T21:20:11.940423Z").is_some());
        assert_eq!(parse_expiry("2026-09-06T21:20:11.940423"), parse_expiry("2026-09-06T21:20:11.940423Z"));
    }
}
