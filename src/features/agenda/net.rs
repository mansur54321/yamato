//! Plumbing shared by the HTTP sources (Todoist, Google Calendar, Open-Meteo): an
//! agent with a 10 s timeout, failure texts that are safe to log, worker threads,
//! polling with exponential backoff and the on-disk JSON cache.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gio, glib};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::util;

/// A failure description for logs and status lines. It never holds URLs, tokens or
/// response bodies: Google calendar ids are e-mail addresses.
pub type Failure = String;

const FIRST_RETRY: Duration = Duration::from_secs(30);
const MAX_RETRY: Duration = Duration::from_secs(30 * 60);

pub fn agent() -> ureq::Agent {
    util::http_agent().clone()
}

pub fn describe(e: &ureq::Error) -> Failure {
    match e {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        ureq::Error::Timeout(_) => "timeout".into(),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::ConnectionFailed => "connection failed".into(),
        ureq::Error::Io(e) => format!("i/o error ({:?})", e.kind()),
        ureq::Error::Json(_) => "unexpected response".into(),
        _ => "request failed".into(),
    }
}

/// Percent-encodes one URL path segment.
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Runs `work` sequentially on GLib's shared blocking thread pool (keeping zero
/// idle OS threads or glibc thread arenas between polls) and hands each reply to
/// `on_reply` on the main loop.
pub fn spawn_worker<Req: Send + 'static, Rep: Send + 'static>(
    name: &str,
    work: impl FnMut(Req) -> Rep + Send + 'static,
    on_reply: impl Fn(Rep) + 'static,
) -> async_channel::Sender<Req> {
    let (requests, inbox) = async_channel::unbounded::<Req>();
    let name = name.to_owned();
    glib::spawn_future_local(async move {
        let mut work = Some(work);
        while let Ok(request) = inbox.recv().await {
            let Some(mut worker) = work.take() else { break };
            match gio::spawn_blocking(move || {
                let reply = worker(request);
                (worker, reply)
            })
            .await
            {
                Ok((worker, reply)) => {
                    work = Some(worker);
                    on_reply(reply);
                }
                Err(_) => {
                    log::warn!("{name}: worker task panicked");
                    break;
                }
            }
        }
    });
    requests
}

/// Polls a source every `every` while it answers and backs off exponentially while
/// it fails. The fetch itself is asynchronous: whoever handles the answer calls
/// `done`.
pub struct Poller {
    every: Duration,
    backoff: Cell<Duration>,
    timer: RefCell<Option<glib::SourceId>>,
    last: Cell<Option<Instant>>,
    busy: Cell<bool>,
    again: Cell<bool>,
    fetch: Box<dyn Fn()>,
}

impl Poller {
    pub fn new(every: Duration, fetch: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            every,
            backoff: Cell::new(FIRST_RETRY),
            timer: RefCell::new(None),
            last: Cell::new(None),
            busy: Cell::new(false),
            again: Cell::new(false),
            fetch: Box::new(fetch),
        })
    }

    pub fn fetch_now(self: &Rc<Self>) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        if self.busy.replace(true) {
            self.again.set(true);
            return;
        }
        self.last.set(Some(Instant::now()));
        (self.fetch)();
    }

    /// Fetches unless the last attempt is younger than `age` (panels call this on open).
    pub fn refresh_if_older(self: &Rc<Self>, age: Duration) {
        if !self.busy.get() && self.last.get().is_none_or(|t| t.elapsed() >= age) {
            self.fetch_now();
        }
    }

    /// Stops scheduled retries (e.g. when credentials are not configured).
    pub fn stop(&self) {
        self.busy.set(false);
        self.again.set(false);
        if let Some(old) = self.timer.take() {
            old.remove();
        }
    }

    pub fn done(self: &Rc<Self>, ok: bool) {
        self.busy.set(false);
        if self.again.take() {
            self.fetch_now();
            return;
        }
        let delay = if ok {
            self.backoff.set(FIRST_RETRY);
            self.every
        } else {
            let delay = self.backoff.get();
            self.backoff.set((delay * 2).min(MAX_RETRY));
            delay
        };
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(delay, move || {
            if let Some(poller) = weak.upgrade() {
                // The source is finishing right now; forget its id instead of removing it.
                poller.timer.take();
                poller.fetch_now();
            }
        });
        if let Some(old) = self.timer.replace(Some(id)) {
            old.remove();
        }
    }
}

/// Logs each kind of failure once, until the source works again.
#[derive(Default)]
pub struct Warned(RefCell<Vec<Failure>>);

impl Warned {
    pub fn fail(&self, source: &str, failure: &str) {
        let mut seen = self.0.borrow_mut();
        if seen.iter().any(|f| f == failure) {
            log::debug!("{source}: {failure}");
        } else {
            log::warn!("{source}: {failure}");
            seen.push(failure.to_owned());
        }
    }

    pub fn ok(&self, source: &str) {
        if !self.0.borrow().is_empty() {
            self.0.borrow_mut().clear();
            log::info!("{source}: working again");
        }
    }
}

pub fn load_cache<T: DeserializeOwned>(name: &str) -> Option<T> {
    let bytes = std::fs::read(util::cache_dir().join(name)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Called from worker threads. Caches hold personal data, so they are private files.
pub fn save_cache<T: Serialize>(name: &str, value: &T) {
    let path = util::cache_dir().join(name);
    let Ok(json) = serde_json::to_vec(value) else {
        return;
    };
    match util::write_atomic(&path, &json) {
        Ok(()) => {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Err(e) => log::debug!("cache {name}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(encode_segment("a.b-c_d~9"), "a.b-c_d~9");
        assert_eq!(encode_segment("me@example.com"), "me%40example.com");
        assert_eq!(encode_segment("x#y/z w"), "x%23y%2Fz%20w");
    }
}
