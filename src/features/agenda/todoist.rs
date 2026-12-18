//! Todoist API v1: active tasks, today's completions, closing and
//! adding a task.
//! The token lives only in the worker thread. Without a token the list is the
//! local one quickshell ii kept, `[{"content", "done"}]` in its todo.json.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::dates;
use super::net::{self, Failure};

pub const API: &str = "https://api.todoist.com/api/v1";
const CACHE: &str = "agenda-todoist.json";
const MAX_PAGES: usize = 20;
/// Ids of local tasks: this prefix and the index in todo.json, which never shifts
/// because finished tasks stay in the file.
pub const LOCAL: &str = "local:";

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[cfg_attr(test, derive(Debug))]
pub struct Task {
    pub id: String,
    pub content: String,
    /// 4 is Todoist's p1 (urgent), 1 is p4.
    #[serde(default = "lowest_priority")]
    pub priority: u8,
    #[serde(default)]
    pub due: Option<Due>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[cfg_attr(test, derive(Debug))]
pub struct Due {
    pub date: String,
}

fn lowest_priority() -> u8 {
    1
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(test, derive(Debug))]
pub enum When {
    Day(NaiveDate),
    At(DateTime<Local>),
}

impl When {
    pub fn day(self) -> NaiveDate {
        match self {
            When::Day(day) => day,
            When::At(at) => at.date_naive(),
        }
    }
}

/// Todoist due dates: `YYYY-MM-DD` (all day), `YYYY-MM-DDTHH:MM:SS` (floating local
/// time) or the same with `Z` (a fixed time in UTC).
pub fn parse_due(date: &str) -> Option<When> {
    if let Ok(day) = NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        return Some(When::Day(day));
    }
    let (naive, utc) = match date.strip_suffix('Z') {
        Some(rest) => (rest, true),
        None => (date, false),
    };
    let naive = NaiveDateTime::parse_from_str(naive, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    let at = if utc {
        Utc.from_utc_datetime(&naive).with_timezone(&Local)
    } else {
        Local.from_local_datetime(&naive).earliest()?
    };
    Some(When::At(at))
}

impl Task {
    pub fn when(&self) -> Option<When> {
        self.due.as_ref().and_then(|d| parse_due(&d.date))
    }

    /// Display priority: 1 (urgent) … 4 (none).
    pub fn level(&self) -> u8 {
        5 - self.priority.clamp(1, 4)
    }
}

/// Overdue first, then today's, undated, and later ones: timed tasks by time, the
/// rest by priority.
pub fn sort(tasks: &mut [Task], today: NaiveDate) {
    tasks.sort_by_cached_key(|t| {
        let when = t.when();
        let day = when.map_or(NaiveDate::MAX, When::day);
        let at = match when {
            Some(When::At(at)) => Some(at),
            _ => None,
        };
        let later = match when {
            Some(_) if day <= today => 0,
            None => 1,
            Some(_) => 2,
        };
        (later, day, at.is_none(), at, t.level())
    });
}

/// A page of a cursor-paginated list: tasks come as `results`, completions as `items`.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Page<T> {
    #[serde(default, alias = "items")]
    pub results: Vec<T>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct Done {
    pub id: String,
}

/// Follows `next_cursor` until it runs out (or `MAX_PAGES`, against a looping cursor).
pub fn pages<T, E>(mut get: impl FnMut(Option<&str>) -> Result<Page<T>, E>) -> Result<Vec<T>, E> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = get(cursor.as_deref())?;
        all.extend(page.results);
        cursor = page.next_cursor.filter(|c| !c.is_empty());
        if cursor.is_none() {
            break;
        }
    }
    Ok(all)
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Snapshot {
    /// The local day `done` counts.
    pub day: NaiveDate,
    pub tasks: Vec<Task>,
    /// Ids of tasks completed that day, one entry per completion.
    pub done: Vec<String>,
    /// From the local todo.json, not Todoist.
    #[serde(default)]
    pub local: bool,
}

pub enum Request {
    LoadCache,
    Fetch(NaiveDate),
    Close(String),
    /// A new task due today (a local one without a token).
    Add(String),
}

pub enum Reply {
    Cached(Option<Snapshot>),
    Fetched(Result<Snapshot, Failure>),
    Closed(String, Result<(), Failure>),
    Added(Result<(), Failure>),
}

#[derive(Deserialize, Serialize)]
struct LocalItem {
    content: String,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_day: Option<NaiveDate>,
}

/// The task list kept on this machine when there is no Todoist token. A list
/// that illogical-impulse (quickshell ii) already keeps is shared with it.
fn local_path() -> PathBuf {
    let own = crate::util::state_dir().join("todo.json");
    let shared = crate::util::state_dir().with_file_name("quickshell/user/todo.json");
    if !own.exists() && shared.exists() { shared } else { own }
}

fn local_items(path: &Path) -> Vec<LocalItem> {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_local(path: &Path, items: &[LocalItem]) -> Result<(), Failure> {
    let json = serde_json::to_vec(items).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, &json).map_err(|e| e.to_string())
}

fn local_snapshot(day: NaiveDate, items: &[LocalItem]) -> Snapshot {
    let tasks = items
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.done)
        .map(|(i, item)| Task { id: format!("{LOCAL}{i}"), content: item.content.clone(), priority: 1, due: None })
        .collect();
    let done = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.done && item.done_day == Some(day))
        .map(|(i, _)| format!("{LOCAL}{i}"))
        .collect();
    Snapshot { day, tasks, done, local: true }
}

fn close_local(path: &Path, id: &str) -> Result<(), Failure> {
    let mut items = local_items(path);
    let item = id
        .strip_prefix(LOCAL)
        .and_then(|i| i.parse::<usize>().ok())
        .and_then(|i| items.get_mut(i))
        .ok_or("no such local task")?;
    item.done = true;
    item.done_day = Some(chrono::Local::now().date_naive());
    save_local(path, &items)
}

fn add_local(path: &Path, content: String) -> Result<(), Failure> {
    let mut items = local_items(path);
    items.push(LocalItem { content, done: false, done_day: None });
    save_local(path, &items)
}

/// `todoist-token` in the config dir (for a session whose keyring stays locked), else
/// the keyring, else `TODOIST_API_TOKEN`.
fn lookup_token() -> Option<String> {
    let file = std::fs::read_to_string(crate::util::config_dir().join("todoist-token"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if file.is_some() {
        return file;
    }
    let keyring = Command::new("secret-tool")
        .args(["lookup", "yamato", "todoist"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    keyring.or_else(|| {
        std::env::var("TODOIST_API_TOKEN")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    })
}

fn get_page<T: DeserializeOwned>(
    agent: &ureq::Agent,
    token: &str,
    path: &str,
    query: &[(&str, &str)],
    cursor: Option<&str>,
) -> Result<Page<T>, ureq::Error> {
    let mut request = agent
        .get(format!("{API}{path}"))
        .header("Authorization", format!("Bearer {token}"))
        .query("limit", "200");
    for (key, value) in query {
        request = request.query(*key, *value);
    }
    if let Some(cursor) = cursor {
        request = request.query("cursor", cursor);
    }
    request.call()?.body_mut().read_json()
}

fn fetch(agent: &ureq::Agent, token: &str, day: NaiveDate) -> Result<Snapshot, ureq::Error> {
    let mut tasks: Vec<Task> = pages(|cursor| get_page(agent, token, "/tasks", &[], cursor))?;
    sort(&mut tasks, day);
    let since = dates::utc_stamp(dates::local_midnight(day));
    let until = dates::utc_stamp(dates::local_midnight(day.succ_opt().unwrap_or(day)));
    let done: Vec<Done> = pages(|cursor| {
        get_page(
            agent,
            token,
            "/tasks/completed/by_completion_date",
            &[("since", since.as_str()), ("until", until.as_str())],
            cursor,
        )
    })?;
    Ok(Snapshot { day, tasks, done: done.into_iter().map(|d| d.id).collect(), local: false })
}

/// Checks the token once and remembers absence (`Some(None)`) so a local-only
/// setup does not spawn `secret-tool` every 5 minutes.
fn ensure_token(token: &mut Option<Option<String>>) -> Option<String> {
    token.get_or_insert_with(lookup_token).clone()
}

/// The worker loop body: owns the agent and the token.
pub fn worker() -> impl FnMut(Request) -> Reply + Send + 'static {
    let agent = net::agent();
    let mut token: Option<Option<String>> = None;
    let rejected = |e: &ureq::Error| matches!(e, ureq::Error::StatusCode(401 | 403));
    move |request| match request {
        Request::LoadCache => Reply::Cached(net::load_cache(CACHE)),
        Request::Fetch(day) => {
            let Some(secret) = ensure_token(&mut token) else {
                return Reply::Fetched(Ok(local_snapshot(day, &local_items(&local_path()))));
            };
            let result = fetch(&agent, &secret, day);
            match result {
                Ok(snapshot) => {
                    net::save_cache(CACHE, &snapshot);
                    Reply::Fetched(Ok(snapshot))
                }
                Err(e) => {
                    if rejected(&e) {
                        token = None;
                    }
                    Reply::Fetched(Err(net::describe(&e)))
                }
            }
        }
        Request::Close(id) if id.starts_with(LOCAL) => {
            let result = close_local(&local_path(), &id);
            Reply::Closed(id, result)
        }
        Request::Add(content) => {
            let Some(secret) = ensure_token(&mut token) else {
                return Reply::Added(add_local(&local_path(), content));
            };
            let result = agent
                .post(format!("{API}/tasks"))
                .header("Authorization", format!("Bearer {secret}"))
                .send_json(serde_json::json!({ "content": content, "due_string": "today", "due_lang": "en" }));
            if result.as_ref().is_err_and(rejected) {
                token = None;
            }
            Reply::Added(result.map(drop).map_err(|e| net::describe(&e)))
        }
        Request::Close(id) => {
            let Some(secret) = ensure_token(&mut token) else {
                return Reply::Closed(id, Err("no token".into()));
            };
            let url = format!("{API}/tasks/{}/close", net::encode_segment(&id));
            let result = agent
                .post(url)
                .header("Authorization", format!("Bearer {secret}"))
                .send_empty();
            match result {
                Ok(_) => Reply::Closed(id, Ok(())),
                Err(e) => {
                    if rejected(&e) {
                        token = None;
                    }
                    Reply::Closed(id, Err(net::describe(&e)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn task(id: &str, priority: u8, due: Option<&str>) -> Task {
        Task {
            id: id.into(),
            content: String::new(),
            priority,
            due: due.map(|d| Due { date: d.into() }),
        }
    }

    #[test]
    fn due_dates() {
        let day = NaiveDate::from_ymd_opt(2026, 10, 22).unwrap();
        assert_eq!(parse_due("2026-10-22"), Some(When::Day(day)));
        let Some(When::At(floating)) = parse_due("2026-10-22T14:30:00") else { panic!() };
        assert_eq!((floating.date_naive(), floating.hour(), floating.minute()), (day, 14, 30));
        let Some(When::At(utc)) = parse_due("2026-10-22T09:30:00.000000Z") else { panic!() };
        assert_eq!(utc.with_timezone(&Utc).hour(), 9);
        assert_eq!(parse_due("tomorrow"), None);
    }

    #[test]
    fn priority_levels() {
        assert_eq!(task("a", 4, None).level(), 1);
        assert_eq!(task("a", 1, None).level(), 4);
        assert_eq!(task("a", 0, None).level(), 4);
    }

    #[test]
    fn ordering() {
        let mut tasks = vec![
            task("today-p4", 1, Some("2026-10-22")),
            task("today-at-15", 1, Some("2026-10-22T15:00:00")),
            task("today-p1", 4, Some("2026-10-22")),
            task("overdue", 1, Some("2026-10-20")),
            task("today-at-09", 1, Some("2026-10-22T09:00:00")),
            task("tomorrow", 4, Some("2026-10-23")),
            task("undated", 1, None),
        ];
        sort(&mut tasks, NaiveDate::from_ymd_opt(2026, 10, 22).unwrap());
        let ids: Vec<_> = tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["overdue", "today-at-09", "today-at-15", "today-p1", "today-p4", "undated", "tomorrow"]);
    }

    #[test]
    fn page_parsing() {
        let page: Page<Task> = serde_json::from_str(
            r#"{"results":[{"id":"1","content":"x","priority":4,"due":{"date":"2026-10-22","string":"today","is_recurring":false}},
                           {"id":"2","content":"y","priority":1,"due":null}],
                "next_cursor":"abc"}"#,
        )
        .unwrap();
        assert_eq!(page.results.len(), 2);
        assert_eq!(page.next_cursor.as_deref(), Some("abc"));
        assert_eq!(page.results[1].due, None);

        let done: Page<Done> = serde_json::from_str(r#"{"items":[{"id":"7","completed_at":"x"}]}"#).unwrap();
        assert_eq!((done.results.len(), done.next_cursor), (1, None));
        let last: Page<Done> = serde_json::from_str(r#"{"results":[],"next_cursor":null}"#).unwrap();
        assert!(last.results.is_empty() && last.next_cursor.is_none());
    }

    #[test]
    fn pagination_follows_cursor() {
        let mut seen = Vec::new();
        let all = pages(|cursor| {
            seen.push(cursor.map(str::to_owned));
            let (results, next) = match cursor {
                None => (vec![1, 2], Some("p2".to_owned())),
                Some("p2") => (vec![3], Some(String::new())),
                Some(_) => unreachable!(),
            };
            Ok::<_, ()>(Page { results, next_cursor: next })
        })
        .unwrap();
        assert_eq!(all, [1, 2, 3]);
        assert_eq!(seen, [None, Some("p2".to_owned())]);

        let mut calls = 0;
        let looping = pages(|_| {
            calls += 1;
            Ok::<_, ()>(Page { results: vec![0], next_cursor: Some("again".into()) })
        })
        .unwrap();
        assert_eq!((looping.len(), calls), (MAX_PAGES, MAX_PAGES));
    }

    #[test]
    fn local_list_reads_quickshell_todo() {
        let items: Vec<LocalItem> =
            serde_json::from_str(r#"[{"content":"a","done":true},{"content":"b","done":false},{"content":"c"}]"#).unwrap();
        let snapshot = local_snapshot(NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(), &items);
        let ids: Vec<&str> = snapshot.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["local:1", "local:2"]);
        assert!(snapshot.local && snapshot.tasks.iter().all(|t| t.due.is_none()));
    }

    #[test]
    fn local_tasks_add_and_close_in_place() {
        let path = std::env::temp_dir().join(format!("yamato-todo-test-{}.json", std::process::id()));
        std::fs::write(&path, r#"[{"content":"a","done":false}]"#).unwrap();
        add_local(&path, "b".into()).unwrap();
        close_local(&path, "local:0").unwrap();
        assert!(close_local(&path, "local:9").is_err());
        let items = local_items(&path);
        std::fs::remove_file(&path).unwrap();
        let state: Vec<(&str, bool)> = items.iter().map(|i| (i.content.as_str(), i.done)).collect();
        assert_eq!(state, [("a", true), ("b", false)]);
    }
}
