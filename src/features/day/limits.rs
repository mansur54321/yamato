//! Both CLIs own their sign-in state. Only display fields leave the worker.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use chrono::{DateTime, Local};
use gtk::{gio, prelude::*};
use serde_json::{Value, json};

use super::{column, text};

#[derive(Debug)]
struct Window {
    left: f64,
    reset: Option<DateTime<Local>>,
}

impl Window {
    fn read(data: &Value, used: &str) -> Option<Self> {
        let stamp = if !data["resetsAt"].is_null() { &data["resetsAt"] } else { &data["resets_at"] };
        let reset = if let Some(ts) = stamp.as_i64() {
            DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&Local))
        } else {
            stamp.as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Local))
        };
        Some(Self { left: (100. - data[used].as_f64()?).clamp(0., 100.), reset })
    }
}

#[derive(Debug, Default)]
struct Account {
    title: String,
    note: String,
    active: bool,
    hours: Option<Window>,
    week: Option<Window>,
}

fn codex(data: &Value) -> Option<Account> {
    let limits = data["rateLimitsByLimitId"].get("codex").filter(|v| v.is_object()).unwrap_or(&data["rateLimits"]);
    if !limits.is_object() || limits["limitId"].as_str().is_some_and(|id| id != "codex") {
        return None;
    }
    let credits = &limits["credits"];
    let balance = credits["balance"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| credits["balance"].as_f64())
        .filter(|v| v.is_finite());
    let note = if credits["unlimited"] == true {
        t!("Unlimited").to_owned()
    } else if let Some(n) = balance {
        t!("Credits · {}", format!("{n:.2}").replace('.', tc!("decimal separator", ".")))
    } else {
        t!("Credits —").to_owned()
    };
    let mut account = Account { title: "Codex".into(), note, ..Default::default() };
    for slot in ["primary", "secondary"] {
        let window = &limits[slot];
        match window["windowDurationMins"].as_u64() {
            Some(300) => account.hours = Window::read(window, "usedPercent"),
            Some(10080) => account.week = Window::read(window, "usedPercent"),
            _ => {}
        }
    }
    Some(account)
}

fn claude(data: &Value) -> Vec<Account> {
    let mut rows = Vec::new();
    for a in data["accounts"].as_array().into_iter().flatten() {
        let Some(slot) = a["number"].as_u64() else {
            continue;
        };
        let active = a["active"] == true;
        let title = format!("Claude {slot:02}");
        let mut row = Account { title, active, ..Default::default() };
        if a["usageStatus"] == "ok" {
            let plan = a["plan"]["label"].as_str().unwrap_or("Claude Code");
            row.note = if active { t!("{} · active", plan) } else { plan.to_owned() };
            row.hours = Window::read(&a["usage"]["fiveHour"], "pct");
            row.week = Window::read(&a["usage"]["sevenDay"], "pct");
        } else {
            row.note = t!("No data").into();
        }
        rows.push(row);
    }
    rows
}

// Use stdio only. Send no turns, prompts or account-switch commands.
fn read_codex() -> Option<Account> {
    let mut child = Command::new("timeout")
        .args(["-k", "1", "12", "codex", "app-server", "--stdio"])
        .current_dir(std::env::var_os("HOME")?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stderr = child.stderr.take();
    let result = (|| {
        let mut input = child.stdin.take()?;
        let mut lines = BufReader::new(child.stdout.take()?).lines();
        let mut response = |id: u8| -> Option<Value> {
            for line in &mut lines {
                let msg: Value = serde_json::from_str(&line.ok()?).ok()?;
                if msg["id"] == id {
                    return msg.get("result").cloned();
                }
            }
            None
        };
        let info = json!({"name":"yamato","title":"Yamato","version":env!("CARGO_PKG_VERSION")});
        writeln!(input, "{}", json!({"id":1, "method":"initialize", "params":{"clientInfo":info}})).ok()?;
        response(1)?;
        writeln!(input, "{}", json!({"method":"initialized"})).ok()?;
        writeln!(input, "{}", json!({"method":"account/rateLimits/read","id":2,"params":{}})).ok()?;
        codex(&response(2)?)
    })();
    let _ = child.kill();
    let _ = child.wait();
    if result.is_some() {
        return result;
    }
    let mut err_buf = String::new();
    if let Some(s) = stderr.as_mut() {
        let _ = s.take(4096).read_to_string(&mut err_buf);
    }
    let lower = err_buf.to_ascii_lowercase();
    if lower.contains("refresh token has expired") || lower.contains("sign in again") || lower.contains("not logged in") {
        return Some(Account { title: "Codex".into(), note: t!("Sign-in required ({})", "codex login"), ..Default::default() });
    }
    None
}

fn claude_plan_label(sub_type: Option<&str>, tier: Option<&str>) -> String {
    let tier = tier.unwrap_or_default().to_ascii_lowercase();
    if tier.contains("max_20x") {
        return "Max 20x".into();
    }
    if tier.contains("max_5x") {
        return "Max 5x".into();
    }
    match sub_type.unwrap_or_default().to_ascii_lowercase().as_str() {
        "max" => "Max".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "enterprise" => "Enterprise".into(),
        _ => "Claude Code".into(),
    }
}

fn parse_claude_oauth_usage(data: &Value, plan: String) -> Account {
    let hours = Window::read(&data["five_hour"], "utilization");
    let week = Window::read(&data["seven_day"], "utilization");
    Account { title: "Claude".into(), note: t!("{} · active", plan), active: true, hours, week }
}

/// Fallback when `cswap` is not installed (e.g. single-account laptop): reads
/// Claude Code's own `~/.claude/.credentials.json` and queries Anthropic's OAuth usage endpoint.
fn read_claude_direct() -> Option<Account> {
    let creds_path = PathBuf::from(std::env::var_os("HOME")?).join(".claude/.credentials.json");
    let text = std::fs::read_to_string(creds_path).ok()?;
    let creds: Value = serde_json::from_str(&text).ok()?;
    let oauth = creds.get("claudeAiOauth")?;
    let token = oauth.get("accessToken")?.as_str()?.trim();
    if token.is_empty() {
        return None;
    }
    let plan = claude_plan_label(
        oauth.get("subscriptionType").and_then(|v| v.as_str()),
        oauth.get("rateLimitTier").and_then(|v| v.as_str()),
    );
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(6)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut resp = agent
        .get("https://api.anthropic.com/api/oauth/usage")
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "yamato/0.1")
        .call()
        .ok()?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Some(Account { title: "Claude".into(), note: t!("Sign-in required ({})", "claude"), active: true, ..Default::default() });
    }
    if status != 200 {
        return Some(Account { title: "Claude".into(), note: t!("No connection").into(), active: true, ..Default::default() });
    }
    let body = resp.body_mut().read_to_string().ok()?;
    let data: Value = serde_json::from_str(&body).ok()?;
    Some(parse_claude_oauth_usage(&data, plan))
}

fn read_claude() -> Vec<Account> {
    let from_cswap = Command::new("timeout")
        .args(["-k", "1", "12", "cswap", "list", "--json"])
        .output()
        .ok()
        .filter(|p| p.status.success())
        .and_then(|p| serde_json::from_slice(&p.stdout).ok())
        .map(|data| claude(&data))
        .unwrap_or_default();
    if !from_cswap.is_empty() {
        return from_cswap;
    }
    read_claude_direct().into_iter().collect()
}

fn meter(window: Option<&Window>) -> gtk::Box {
    let cell = column("day-meter");
    let now = Local::now();
    let Some(w) = window.filter(|w| w.reset.is_none_or(|r| r > now)) else {
        let blank = text("—", "day-note");
        blank.set_xalign(1.);
        cell.append(&blank);
        cell.set_tooltip_text(Some(t!("No data for this limit right now")));
        return cell;
    };
    let value = gtk::Box::builder().spacing(6).build();
    let gauge = gtk::ProgressBar::builder().valign(gtk::Align::Center).hexpand(true).fraction(w.left / 100.).build();
    if w.left <= 10. {
        cell.add_css_class("low");
    }
    let pct = if w.left > 0. && w.left < 1. { "<1%".into() } else { format!("{:.0}%", w.left) };
    value.append(&gauge);
    value.append(&text(&pct, "day-value"));
    cell.append(&value);
    if let Some(reset) = w.reset {
        let stamp = reset.format("%d.%m · %H:%M").to_string();
        let label = text(&stamp, "day-note");
        label.set_xalign(1.);
        cell.append(&label);
        cell.set_tooltip_text(Some(&t!("{} left · resets {} local time", pct, stamp)));
    }
    cell
}

fn render(root: &gtk::Box, rows: Vec<Account>) {
    while let Some(child) = root.first_child() {
        root.remove(&child);
    }
    let line = |name: &gtk::Widget, hours: &gtk::Widget, week: &gtk::Widget| {
        let row = gtk::Box::builder().spacing(14).build();
        name.set_hexpand(true);
        row.append(name);
        for item in [hours, week] {
            item.set_width_request(90);
            item.set_hexpand(false);
            item.set_valign(gtk::Align::Center);
            row.append(item);
        }
        root.append(&row);
    };
    let heading = |s| {
        let l = text(s, "day-note");
        l.set_xalign(1.);
        l
    };
    line(
        text(t!("Remaining quota"), "day-title").upcast_ref(),
        heading(t!("5 hours")).upcast_ref(),
        heading(t!("Week")).upcast_ref(),
    );
    for row in rows {
        let name = column("day-limit");
        let title = text(&row.title, "day-agent-label");
        if row.active {
            title.add_css_class("active");
        }
        name.append(&title);
        name.append(&text(&row.note, "day-note"));
        line(name.upcast_ref(), meter(row.hours.as_ref()).upcast_ref(), meter(row.week.as_ref()).upcast_ref());
    }
}

pub(super) async fn refresh(root: gtk::glib::WeakRef<gtk::Box>) {
    let codex = gio::spawn_blocking(read_codex);
    let claude = gio::spawn_blocking(read_claude);
    let unavailable =
        |title: &str| Account { title: title.into(), note: t!("No connection").into(), ..Default::default() };
    let mut rows = vec![codex.await.ok().flatten().unwrap_or_else(|| unavailable("Codex"))];
    let accounts = claude.await.unwrap_or_default();
    if accounts.is_empty() && gtk::glib::find_program_in_path("cswap").is_some() {
        rows.push(unavailable("Claude"));
    } else {
        rows.extend(accounts);
    }
    if let Some(root) = root.upgrade() {
        render(&root, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_week_can_be_primary() {
        let a = codex(&json!({"rateLimitsByLimitId":{"codex":{
            "primary":{"usedPercent":100,"windowDurationMins":10080,"resetsAt":1797886884},
            "credits":{"balance":"4781.31111"} }},
            "rateLimits":{"primary":{"usedPercent":31,"windowDurationMins":300}}
        }))
        .unwrap();
        assert!(a.hours.is_none());
        let week = a.week.unwrap();
        assert_eq!(week.left, 0.);
        assert_eq!(week.reset.unwrap().timestamp(), 1797886884);
        assert_eq!(a.note, "Credits · 4781.31");
        crate::i18n::with_lang("ru", || {
            let a = codex(&json!({"rateLimits":{"credits":{"balance":"4781.31111"}}})).unwrap();
            assert_eq!(a.note, "Кредиты · 4781,31");
            let a = codex(&json!({"rateLimits":{"credits":{"unlimited":true}}})).unwrap();
            assert_eq!(a.note, "Безлимит");
        });
    }

    #[test]
    fn separate_limits_and_absent_data() {
        let a = codex(&json!({"rateLimits":{
            "primary":{"windowDurationMins":300,"usedPercent":2.5},
            "secondary":{"windowDurationMins":10080,"usedPercent":null},
            "credits":null
        }}))
        .unwrap();
        assert_eq!(a.hours.unwrap().left, 97.5);
        assert!(a.week.is_none());
        assert_eq!(a.note, "Credits —");
        assert!(codex(&json!({"rateLimits":{"limitId":"other"}})).is_none());
    }

    #[test]
    fn claude_slots_are_independent_and_anonymous() {
        let usage = json!({"fiveHour":{"pct":21.,"resetsAt":"2026-12-16T19:40:00.123+00:00"},
            "sevenDay":{"pct":65.}});
        let rows = claude(&json!({"accounts":[
            {"number":1,"active":false,"usageStatus":"ok","usage":usage,"email":"private"},
            {"number":2,"active":true,"usageStatus":"ok","usage":{"sevenDay":{"pct":7.}}},
            {"number":3,"usageStatus":"stale","usage":usage}]}));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].hours.as_ref().unwrap().left, 79.);
        assert!(rows[0].hours.as_ref().unwrap().reset.is_some());
        assert_eq!(rows[0].week.as_ref().unwrap().left, 35.);
        assert_eq!(rows[1].week.as_ref().unwrap().left, 93.);
        assert!(rows[1].active && rows[1].hours.is_none());
        assert!(rows[2].week.is_none());
        assert!(!format!("{rows:?}").contains("private"));
    }

    #[test]
    fn direct_claude_oauth_usage_parses_windows_and_plan() {
        let data = json!({
            "five_hour": {"utilization": 46.0, "resets_at": "2026-12-17T18:00:00+00:00"},
            "seven_day": {"utilization": 10.0, "resets_at": "2026-12-24T12:00:00+00:00"}
        });
        let acc = parse_claude_oauth_usage(&data, claude_plan_label(Some("max"), Some("default_claude_max_5x")));
        assert_eq!(acc.title, "Claude");
        assert_eq!(acc.note, "Max 5x · active");
        let ru = crate::i18n::with_lang("ru", || parse_claude_oauth_usage(&data, "Max 5x".into()));
        assert_eq!(ru.note, "Max 5x · активен");
        assert!(acc.active);
        assert_eq!(acc.hours.as_ref().unwrap().left, 54.0);
        assert!(acc.hours.as_ref().unwrap().reset.is_some());
        assert_eq!(acc.week.as_ref().unwrap().left, 90.0);
    }
}
