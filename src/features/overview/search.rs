//! What the overview's search finds, as in quickshell ii's LauncherSearch: the
//! prefix picks the source (`;` clipboard, `:` emoji), otherwise apps come after
//! the prefix's own result (`=`/digit math, `$` command, `?` web), then the `/`
//! actions, then the default command, math and web results.

use std::collections::HashMap;

use gtk::{gio, prelude::*};

pub const ACTION: &str = "/";
pub const APP: &str = ">";
pub const CLIPBOARD: &str = ";";
pub const EMOJIS: &str = ":";
pub const MATH: &str = "=";
pub const SHELL: &str = "$";
pub const WEB: &str = "?";
pub const WINDOW: &str = "@";
const PREFIXES: [&str; 8] = [ACTION, APP, CLIPBOARD, EMOJIS, MATH, SHELL, WEB, WINDOW];

pub const ENGINE: &str = "https://www.google.com/search?q=";
pub const EXCLUDED_SITES: [&str; 1] = ["quora.com"];
pub const TERMINAL: &str = "kitty -1";

/// Built-in `/` actions: ii's original set plus native yamato controls.
pub const ACTIONS: [&str; 20] = [
    "accentcolor",
    "bluetooth",
    "dark",
    "dnd",
    "dt",
    "game",
    "konachanwallpaper",
    "light",
    "lock",
    "night",
    "reload",
    "settings",
    "style",
    "suspend",
    "system",
    "todo",
    "vpn",
    "wallpaper",
    "wifi",
    "wipeclipboard",
];

const EMOJI_SCRIPT: &str = include_str!("../../../scripts/yamato-emoji.sh");

#[derive(Clone)]
pub enum Icon {
    None,
    /// A themed or desktop-entry icon.
    System(gio::Icon),
    /// A Material Symbols ligature.
    Material(&'static str),
    /// Big text (an emoji).
    Text(String),
}

#[derive(Clone)]
pub enum Run {
    /// A desktop entry, its id (for frecency), and whether it wants a terminal.
    App(gio::AppInfo, String, bool),
    /// Focus an already open window by its compositor id.
    FocusWindow(u64),
    /// Text onto the clipboard.
    Copy(String),
    /// A `cliphist list` line, decoded back onto the clipboard.
    Clip(String),
    ClipDelete(String),
    /// A shell command line.
    Shell(String),
    Url(String),
    /// A `/` action with the rest of the query as its argument.
    Action(String, String),
    /// A user script from ii's actions folder.
    Script(String, String),
}

#[derive(Clone)]
pub struct WinEntry {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub workspace: String,
    pub icon: Option<gio::Icon>,
}

#[derive(Clone)]
pub struct Sub {
    pub name: String,
    pub icon: Icon,
    pub run: Run,
}

#[derive(Clone)]
pub struct Item {
    pub name: String,
    /// "App", "Command", "Emoji", "#42"…; hidden for apps.
    pub kind: String,
    pub verb: String,
    pub icon: Icon,
    pub mono: bool,
    pub run: Run,
    pub actions: Vec<Sub>,
    /// The raw `cliphist list` line of a clipboard entry.
    pub clip: Option<String>,
}

impl Item {
    fn new(name: impl Into<String>, kind: &str, verb: &str, icon: Icon, run: Run) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            verb: verb.into(),
            icon,
            mono: false,
            run,
            actions: Vec::new(),
            clip: None,
        }
    }
}

// Groups follow desktop entry keys. Specific keys win over broad ones,
// e.g. a chat app can also advertise Network and Utility.
pub const GROUPS: &[(&str, &str, &[&str])] = &[
    (m!("Frequent"), "history", &[]),
    (m!("All"), "apps", &[]),
    (m!("Communication"), "forum", &["Chat", "InstantMessaging", "Email", "Telephony", "VideoConference"]),
    (m!("Internet"), "language", &["Network", "WebBrowser", "FileTransfer"]),
    (m!("Development"), "code", &["Development", "IDE", "Debugger", "RevisionControl"]),
    (m!("Graphics"), "palette", &["Graphics", "Photography", "RasterGraphics", "VectorGraphics"]),
    (m!("Multimedia"), "headphones", &["AudioVideo", "Audio", "Video", "Player", "Recorder"]),
    (m!("Games"), "sports_esports", &["Game"]),
    (m!("Office and study"), "school", &["Office", "Education", "Science", "Documentation"]),
    (m!("System"), "memory", &["System", "Settings", "Monitor", "TerminalEmulator"]),
    (m!("Utilities"), "build", &["Utility", "Accessories", "TextEditor"]),
    (m!("Other"), "more_horiz", &[]),
];

fn category(keys: &str) -> usize {
    GROUPS.iter().position(|(_, _, tags)| keys.split(';').any(|k| tags.contains(&k)))
        .unwrap_or(GROUPS.len() - 1)
}

pub struct App {
    pub category: usize,
    pub info: gio::AppInfo,
    pub id: String,
    pub name: String,
    /// GenericName, Keywords, Comment and executable stem for rich matching.
    pub keywords: String,
    terminal: bool,
    /// Desktop actions: name and command line without field codes.
    actions: Vec<(String, String)>,
}

/// Desktop entries that ask to be shown, once per id.
pub fn apps() -> Vec<App> {
    let mut seen = std::collections::HashSet::new();
    gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show())
        .filter(|a| seen.insert(a.id().map(|s| s.to_string()).unwrap_or_default()))
        .map(|info| {
            let id = info.id().map(|s| s.to_string()).unwrap_or_default();
            // gio's AppInfo has no Terminal key, keywords or desktop actions; read from the file.
            let file = (!id.is_empty()).then(|| {
                let key = gtk::glib::KeyFile::new();
                key.load_from_data_dirs(format!("applications/{id}"), gtk::glib::KeyFileFlags::KEEP_TRANSLATIONS)
                    .ok()
                    .map(|_| key)
            }).flatten();
            let category = category(&file.as_ref().and_then(|key| key.string("Desktop Entry", "Categories").ok()).unwrap_or_default());
            let (mut terminal, mut actions) = (false, Vec::new());
            let mut kw = Vec::new();
            if let Some(exe) = info.executable().file_name() {
                kw.push(exe.to_string_lossy().into_owned());
            }
            if let Some(desc) = info.description() {
                kw.push(desc.to_string());
            }
            if let Some(key) = file {
                terminal = key.boolean("Desktop Entry", "Terminal").unwrap_or(false);
                if let Ok(generic) = key.locale_string("Desktop Entry", "GenericName", None) {
                    kw.push(generic.to_string());
                }
                for field in ["Name[ru]", "GenericName[ru]", "Keywords[ru]"] {
                    if let Ok(extra) = key.string("Desktop Entry", field) { kw.push(extra.to_string()); }
                }
                if let Ok(list) = key.locale_string_list("Desktop Entry", "Keywords", None) {
                    for w in list {
                        kw.push(w.to_string());
                    }
                }
                for a in key.string_list("Desktop Entry", "Actions").unwrap_or_default().iter().take(4) {
                    let group = format!("Desktop Action {a}");
                    if let (Ok(name), Ok(exec)) = (key.locale_string(&group, "Name", Some(crate::i18n::lang())), key.string(&group, "Exec")) {
                        actions.push((name.to_string(), strip_field_codes(&exec)));
                    }
                }
            }
            App {
                category,
                name: info.name().to_string(),
                id,
                keywords: kw.join(" "),
                info,
                terminal,
                actions,
            }
        })
        .collect()
}

/// An Exec line without its %f/%U… field codes.
pub fn strip_field_codes(exec: &str) -> String {
    exec.split_whitespace().filter(|w| !(w.len() == 2 && w.starts_with('%'))).collect::<Vec<_>>().join(" ")
}

/// Lines of the emoji list in `yamato-emoji.sh`: "😀 grinning face …".
pub fn emojis() -> Vec<&'static str> {
    let Some((_, rest)) = EMOJI_SCRIPT.split_once("<<'YAMATO_EMOJI_DATA'\n") else { return Vec::new() };
    let data = rest.split("\nYAMATO_EMOJI_DATA").next().unwrap_or("");
    data.lines().filter(|l| !l.trim().is_empty()).collect()
}

/// Everything a query is answered from.
pub struct Sources<'a> {
    pub apps: &'a [App],
    pub windows: &'a [WinEntry],
    pub frecency: &'a HashMap<String, u32>,
    pub clips: &'a [String],
    pub emojis: &'a [&'static str],
    pub math: &'a str,
    /// Today's rates for `$<amount>`; `None` while loading or after a failure.
    pub rates: Option<&'a super::rates::Rates>,
    /// The currency `$<amount>` is converted to and from, and the others shown.
    pub home: &'a str,
    pub currencies: &'a [String],
    /// What to say instead of conversions when `rates` is `None`.
    pub rates_note: &'a str,
    /// User scripts: (action name, path).
    pub scripts: &'a [(String, String)],
}

pub fn clean_prefix<'a>(query: &'a str, prefix: &str) -> &'a str {
    query.strip_prefix(prefix).unwrap_or(query)
}

/// Returns the active prefix character if the query starts with one.
pub fn active_prefix(query: &str) -> Option<&'static str> {
    PREFIXES.iter().copied().find(|p| query.starts_with(p))
}

/// The query without whichever prefix it starts with: what result names are
/// highlighted against.
pub fn clean_any_prefix(query: &str) -> &str {
    PREFIXES.iter().find_map(|p| query.strip_prefix(p)).unwrap_or(query)
}

/// The expression ii hands to `qalc` for the query.
pub fn math_expression(query: &str) -> &str {
    clean_prefix(query, MATH)
}

/// Whether the query is answered from sources that need the math result: one that
/// asks for it (`=`) or has a number in it. ii calculates every query, and qalc
/// answers plain words with nonsense ("kitt" is "0 t²").
pub fn wants_math(query: &str) -> bool {
    !query.is_empty()
        && !query.starts_with(CLIPBOARD)
        && !query.starts_with(EMOJIS)
        && !query.starts_with(WINDOW)
        && !query.starts_with(ACTION)
        // `$100` is the currency converter; qalc would only echo "$100".
        && super::rates::amount(query).is_none()
        && (query.starts_with(MATH) || query.bytes().any(|b| b.is_ascii_digit()))
}

pub fn is_image(line: &str) -> bool {
    let Some((id, rest)) = line.split_once('\t') else { return false };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    rest.starts_with("[[") && rest.ends_with("]]") && rest.contains("binary data") && {
        rest.split(|c: char| c.is_whitespace()).any(|w| {
            w.split_once('x').is_some_and(|(a, b)| {
                !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit())
            })
        })
    }
}

/// A `cliphist list` line without its id.
pub fn clean_clip(line: &str) -> &str {
    let t = line.trim_start();
    match t.find(char::is_whitespace) {
        Some(i) => t[i..].trim_start(),
        None => "",
    }
}

fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

// Use the other keyboard layout for matching only. The text passed to an
// action, web search or command must always be what the user actually typed.
fn other_layout(needle: &[char]) -> Option<Vec<char>> {
    const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./";
    const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.";
    if needle.len() < 2 || needle.len() > 64 { return None; }
    let latin = needle.iter().any(char::is_ascii_alphabetic);
    let cyrillic = needle.iter().any(|&c| ('а'..='я').contains(&c) || c == 'ё');
    if latin == cyrillic { return None; }
    let (from, to) = if latin { (EN, RU) } else { (RU, EN) };
    Some(needle.iter().map(|&c| from.chars().zip(to.chars())
        .find_map(|(a, b)| (a == c).then_some(b)).unwrap_or(c)).collect())
}

fn find_name(needle: &[char], alternate: Option<&[char]>, name: &str) -> Option<i64> {
    let exact = fuzzy_prepared(needle, name);
    let other = alternate.and_then(|n| fuzzy_prepared(n, name)).map(|s| s - 350);
    exact.max(other)
}

fn matching_windows(query: &str, windows: &[WinEntry], limit: usize) -> Vec<(i64, Item)> {
    let needle = prepare_needle(query);
    let alternate = other_layout(&needle);
    let mut matches: Vec<_> = windows.iter().filter_map(|w| {
        let title = find_name(&needle, alternate.as_deref(), &w.title);
        let app = find_name(&needle, alternate.as_deref(), &w.app_id).map(|s| s - 150);
        title.max(app).map(|s| (s, w))
    }).collect();
    matches.sort_by_key(|(score, _)| -score);
    matches.into_iter().take(limit).map(|(score, w)| {
        let icon = w.icon.clone().map(Icon::System).unwrap_or(Icon::Material("web_asset"));
        let kind = if w.workspace.is_empty() { w.app_id.clone() } else { t!("Desktop {} · {}", w.workspace, w.app_id) };
        (score, Item::new(w.title.clone(), &kind, "Focus", icon, Run::FocusWindow(w.id)))
    }).collect()
}

pub fn query(query: &str, src: &Sources) -> Vec<Item> {
    if query.is_empty() {
        return Vec::new();
    }
    if let Some(search) = query.strip_prefix(CLIPBOARD) {
        return ranked(src.clips.iter(), search, |l| l.as_str())
            .map(|line| {
                // UTF-16 text (browsers' URLs) lists with NULs between letters, and
                // GTK strings cannot hold NUL; the raw line still goes to `cliphist decode`.
                let mut item = Item::new(
                    clean_clip(line).replace('\0', ""),
                    &format!("#{}", first_word(line)),
                    "",
                    Icon::None,
                    Run::Clip(line.clone()),
                );
                item.actions = vec![
                    Sub { name: t!("Copy").into(), icon: Icon::Material("content_copy"), run: Run::Clip(line.clone()) },
                    Sub { name: t!("Delete").into(), icon: Icon::Material("delete"), run: Run::ClipDelete(line.clone()) },
                ];
                item.clip = Some(line.clone());
                item
            })
            .collect();
    }
    if let Some(search) = query.strip_prefix(EMOJIS) {
        return ranked(src.emojis.iter(), search, |l| l)
            .map(|line| {
                let emoji = first_word(line);
                let name = line.trim_start().strip_prefix(emoji).unwrap_or("").trim_start();
                Item::new(name, "Emoji", "Copy", Icon::Text(emoji.into()), Run::Copy(emoji.into()))
            })
            .collect();
    }
    if let Some(search) = query.strip_prefix(WINDOW) {
        return matching_windows(search, src.windows, super::MAX_ROWS).into_iter().map(|(_, item)| item).collect();
    }
    let mut math = Item::new(src.math, "Math result", "Copy", Icon::Material("calculate"), Run::Copy(src.math.into()));
    math.mono = true;
    // A resolved calculation has a single useful action. Explicit shell and
    // search prefixes are still available, as are mixed text and number queries.
    let arithmetic = query.contains(['+', '-', '*', '/', '^', '%', '×', '÷'])
        && query.chars().all(|c| c.is_ascii_digit() || "+-*/^%×÷()., ".contains(c));
    if !src.math.is_empty() && (query.starts_with(MATH) || arithmetic) {
        return vec![math];
    }
    let command_line = clean_prefix(query, SHELL).replace("file://", "");
    let run = if query.starts_with("sudo") {
        let escaped = command_line.replace('\'', r"'\''");
        let shell = std::env::var("SHELL").unwrap_or_default();
        if shell.ends_with("/fish") {
            format!("{TERMINAL} fish -C '{escaped}'")
        } else {
            let sh = if shell.is_empty() { "sh" } else { shell.as_str() };
            format!("{TERMINAL} {sh} -ic '{escaped}; printf \"\\n[done] \"; read -r _'")
        }
    } else {
        command_line.clone()
    };
    let mut command = Item::new(command_line, "Command", "Run", Icon::Material("terminal"), Run::Shell(run));
    command.mono = true;
    let web_query = clean_prefix(query, WEB);
    let mut url = format!("{ENGINE}{web_query}");
    for site in EXCLUDED_SITES {
        url.push_str(&format!(" -site:{site}"));
    }
    let web = Item::new(web_query, "Web search", "Search", Icon::Material("travel_explore"), Run::Url(url));

    let starts_number = query.starts_with(|c: char| c.is_ascii_digit());
    let starts_math = query.starts_with(MATH);
    let starts_shell = query.starts_with(SHELL);
    let starts_web = query.starts_with(WEB);

    let mut out = Vec::new();
    // `$` and a number: the amount in each of the other currencies as the home
    // one, and in the home one as each of them; the usual actions follow below.
    let amount = super::rates::amount(query);
    if let Some(amount) = amount {
        out.extend(currency_items(amount, src));
    }
    if starts_number || starts_math {
        out.push(math.clone());
    } else if starts_shell && amount.is_none() {
        out.push(command.clone());
    } else if starts_web {
        out.push(web.clone());
    }

    let app_needle = prepare_needle(clean_prefix(query, APP));
    let alternate = other_layout(&app_needle);
    let mut app_scored: Vec<(i64, &App)> = src
        .apps
        .iter()
        .filter_map(|a| {
            let by_name = find_name(&app_needle, alternate.as_deref(), &a.name);
            let by_kw = if app_needle.len() >= 2 && !a.keywords.is_empty() {
                fuzzy_prepared(&app_needle, &a.keywords).map(|s| s - 450)
            } else {
                None
            };
            let base = by_name.into_iter().chain(by_kw).max()?;
            let boost = i64::from(src.frecency.get(&a.id).copied().unwrap_or(0).min(20)) * 35;
            Some((base + boost, a))
        })
        .collect();
    app_scored.sort_by_key(|(s, _)| -s);
    if query.starts_with(APP) {
        return app_scored.into_iter().map(|(_, a)| app_item(a)).collect();
    }
    let mut results = app_scored.into_iter().take(super::MAX_ROWS)
        .map(|(score, app)| (score, app_item(app))).collect::<Vec<_>>();
    if active_prefix(query).is_none() && query.trim().chars().count() > 1 {
        results.extend(matching_windows(query, src.windows, 4));
        results.sort_by_key(|(score, _)| -score);
    }
    out.extend(results.into_iter().take(super::MAX_ROWS).map(|(_, item)| item));

    let args = query.split(' ').skip(1).collect::<Vec<_>>().join(" ");
    let builtin = ACTIONS.iter().map(|a| (a.to_string(), None));
    let scripts = src.scripts.iter().map(|(a, path)| (a.clone(), Some(path.clone())));
    for (action, script) in builtin.chain(scripts) {
        let full = format!("{ACTION}{action}");
        if full.starts_with(query) || query.starts_with(&full) {
            let name = if query.starts_with(&full) { query.to_owned() } else { full };
            let run = match script {
                Some(path) => Run::Script(path, args.clone()),
                None => Run::Action(action, args.clone()),
            };
            out.push(Item::new(name, "Action", "Run", Icon::Material("settings_suggest"), run));
        }
    }

    // showDefaultActionsWithoutPrefix
    if !starts_shell {
        out.push(command);
    }
    if !starts_number && !starts_math && wants_math(query) && !src.math.is_empty() {
        out.push(math);
    }
    if !starts_web {
        out.push(web);
    }
    out
}

/// The converter's rows for `amount`: each currency to the home one, then the home
/// one to each. A currency the bank does not list has no row.
fn currency_items(amount: f64, src: &Sources) -> Vec<Item> {
    use super::rates::{format, money};
    let note = |text: &str| vec![Item::new(text, "Currency", "", Icon::Material("currency_exchange"), Run::Copy(String::new()))];
    let Some(rates) = src.rates else { return note(src.rates_note) };
    let home = src.home;
    let kind = t!("Currency · NBK {}", rates.date);
    let row = |text: String, value: f64| {
        let mut item = Item::new(text, &kind, "Copy", Icon::Material("currency_exchange"), Run::Copy(format(value).replace('\u{202f}', "")));
        item.mono = true;
        item
    };
    let amount_text = format(amount);
    let mut out = Vec::new();
    let others = || src.currencies.iter().filter(|code| *code != home);
    for (code, rate) in others().filter_map(|code| Some((code, rates.rate(code, home)?))) {
        let value = amount * rate;
        out.push(row(format!("{} = {}", money(code, &amount_text), money(home, &format(value))), value));
    }
    for (code, rate) in others().filter_map(|code| Some((code, rates.rate(home, code)?))) {
        let value = amount * rate;
        out.push(row(format!("{} = {}", money(home, &amount_text), money(code, &format(value))), value));
    }
    if out.is_empty() {
        return note(&t!("No rate for {} in the bank's list", home));
    }
    out
}

pub(super) fn app_item(app: &App) -> Item {
    let icon = app.info.icon().map(Icon::System).unwrap_or(Icon::Material("apps"));
    let mut item = Item::new(
        app.name.clone(),
        "App",
        "Open",
        icon,
        Run::App(app.info.clone(), app.id.clone(), app.terminal),
    );
    item.actions = app
        .actions
        .iter()
        .map(|(name, exec)| Sub { name: name.clone(), icon: Icon::Material("video_settings"), run: Run::Shell(exec.clone()) })
        .collect();
    item
}

fn prepare_needle(needle: &str) -> Vec<char> {
    needle.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect()
}

/// Rank before constructing the visible items. With no filter the result is
/// already ordered, so only visit the first page of the source.
fn ranked<'a, T>(items: impl Iterator<Item = &'a T>, needle: &str, key: impl Fn(&T) -> &str) -> impl Iterator<Item = &'a T>
where
    T: 'a + ?Sized,
{
    let prepared = prepare_needle(needle);
    if prepared.is_empty() {
        return items.take(super::MAX_ROWS).collect::<Vec<_>>().into_iter();
    }
    let mut scored: Vec<(i64, &T)> = items.filter_map(|t| fuzzy_prepared(&prepared, key(t)).map(|s| (s, t))).collect();
    scored.sort_by_key(|(s, _)| -s);
    scored.into_iter().take(super::MAX_ROWS).map(|(_, t)| t).collect::<Vec<_>>().into_iter()
}

/// Zero-allocation streaming fuzzy score against a pre-lowercased needle.
fn fuzzy_prepared(needle: &[char], hay: &str) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut ni = 0usize;
    let mut score = 0i64;
    let mut last: Option<usize> = None;
    let mut prev_alnum = false;
    let mut hay_len = 0usize;
    for raw in hay.chars() {
        for c in raw.to_lowercase() {
            let i = hay_len;
            hay_len += 1;
            if ni < needle.len() && c == needle[ni] {
                let word_start = i == 0 || !prev_alnum;
                score += match last {
                    Some(l) if l + 1 == i => 10,
                    _ if word_start => 8,
                    Some(l) => -((i - l) as i64).min(10),
                    None => -(i as i64).min(20),
                };
                last = Some(i);
                ni += 1;
            }
            prev_alnum = c.is_alphanumeric();
        }
    }
    (ni == needle.len()).then_some(score * 100 - hay_len as i64)
}

/// A fuzzysort-like score: `None` when `needle` is not a subsequence of `hay`
/// (case-insensitive); contiguous runs, word starts and early matches score higher.
#[cfg(test)]
pub fn fuzzy(needle: &str, hay: &str) -> Option<i64> {
    let prepared = prepare_needle(needle);
    fuzzy_prepared(&prepared, hay)
}

fn push_escaped(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&apos;"),
        _ => out.push(ch),
    }
}

/// The name with the query's letters underlined in order, as ii marks them.
pub fn highlight(name: &str, query: &str, color: &str) -> String {
    if query.is_empty() || name == query {
        return gtk::glib::markup_escape_text(name).to_string();
    }
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut qi = 0;
    let mut out = String::with_capacity(name.len() + q.len() * 36);
    for ch in name.chars() {
        let first_lower = ch.to_lowercase().next();
        if qi < q.len() && first_lower == Some(q[qi]) {
            out.push_str("<u><span foreground=\"");
            out.push_str(color);
            out.push_str("\">");
            push_escaped(&mut out, ch);
            out.push_str("</span></u>");
            qi += 1;
        } else {
            push_escaped(&mut out, ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn desktop_categories_prioritize_specific_actions() {
        let group = |tags| super::GROUPS[super::category(tags)].0;
        assert_eq!(group("Network;InstantMessaging;"), "Communication");
        assert_eq!(group("Utility;Development;IDE;"), "Development");
        assert_eq!(group("AudioVideo;Audio;"), "Multimedia");
        assert_eq!(group("X-Unknown;"), "Other");
        assert_eq!(group(""), "Other");
    }

    use super::*;

    fn src<'a>(clips: &'a [String], emojis: &'a [&'static str], frec: &'a HashMap<String, u32>) -> Sources<'a> {
        Sources { apps: &[], windows: &[], frecency: frec, clips, emojis, math: "4", rates: None, rates_note: "", home: "KZT", currencies: &[], scripts: &[] }
    }

    fn kinds(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.kind.clone()).collect()
    }

    #[test]
    fn dollar_amount_converts_first() {
        let frec = HashMap::new();
        let s = src(&[], &[], &frec);
        let rates = super::super::rates::Rates {
            date: "06.12.2026".into(),
            kzt: [("USD", 500.0), ("EUR", 550.0), ("CNY", 70.0)].map(|(k, v)| (k.to_owned(), v)).into_iter().collect(),
        };
        let codes = ["USD", "EUR", "CNY"].map(String::from);
        let with = Sources { rates: Some(&rates), currencies: &codes, ..s };
        let items = query("$100", &with);
        let names: Vec<&str> = items.iter().take(6).map(|i| i.name.as_str()).collect();
        assert_eq!(names[0], "$100 USD = 50\u{202f}000 ₸");
        assert_eq!(names[2], "¥100 CNY = 7\u{202f}000 ₸");
        assert_eq!(names[3], "100 ₸ = $0.2 USD");
        assert_eq!(names[4], "100 ₸ = €0.1818 EUR");
        assert_eq!(kinds(&items[6..]), ["Web search"]);
        assert!(!wants_math("$100"));
        // Any other home currency: the same rows through the tenge, without itself.
        let dollars = Sources { home: "USD", ..with };
        let names: Vec<String> = query("$110", &dollars).into_iter().take(4).map(|i| i.name).collect();
        assert_eq!(names, ["€110 EUR = $121 USD", "¥110 CNY = $15.40 USD", "$110 USD = €100 EUR", "$110 USD = ¥785.71 CNY"]);
        // Without rates a single row says why; `$ls` stays a command.
        assert_eq!(query("$100", &s)[0].kind, "Currency");
        assert_eq!(kinds(&query("$ls", &s)), ["Command", "Web search"]);
    }

    #[test]
    fn prefixes_pick_the_first_result() {
        let f = HashMap::new();
        let s = src(&[], &[], &f);
        assert_eq!(kinds(&query("2+2", &s)), ["Math result"]);
        assert_eq!(kinds(&query("=2+2", &s)), ["Math result"]);
        assert_eq!(kinds(&query("(2 + 2) * 5", &s)), ["Math result"]);
        assert_eq!(query("?2+2", &s)[0].kind, "Web search");
        assert_eq!(kinds(&query("$ls", &s)), ["Command", "Web search"]);
        assert_eq!(kinds(&query("?rust", &s)), ["Web search", "Command"]);
        assert_eq!(kinds(&query("hello", &s)), ["Command", "Web search"]);
        assert_eq!(kinds(&query("tax 15%", &s)), ["Command", "Math result", "Web search"]);
        assert!(query("", &s).is_empty());
    }

    #[test]
    fn default_results_read_like_ii() {
        let f = HashMap::new();
        let s = src(&[], &[], &f);
        let r = query("$echo hi", &s);
        assert_eq!(r[0].name, "echo hi");
        let r = query("?rust gtk", &s);
        assert_eq!(r[0].name, "rust gtk");
        assert!(matches!(&r[0].run, Run::Url(u) if u == "https://www.google.com/search?q=rust gtk -site:quora.com"));
        let r = query("sudo pacman -Syu", &s);
        assert!(matches!(&r[0].run, Run::Shell(c) if c.starts_with(TERMINAL) && c.contains("sudo pacman -Syu")));
    }

    #[test]
    fn actions_match_by_prefix_both_ways() {
        let f = HashMap::new();
        let s = src(&[], &[], &f);
        let r = query("/d", &s);
        assert_eq!(r[0].name, "/dark");
        let r = query("/todo buy milk", &s);
        assert_eq!(r[0].name, "/todo buy milk");
        assert!(matches!(&r[0].run, Run::Action(a, args) if a == "todo" && args == "buy milk"));
        assert!(query("dark", &s).iter().all(|i| i.kind != "Action"));
    }

    #[test]
    fn ranking_limits_rows_after_matching() {
        let mut entries: Vec<_> = (0..250).map(|n| format!("item {n}")).collect();
        entries.push("target".to_owned());
        let all: Vec<_> = ranked(entries.iter(), "", String::as_str).collect();
        assert_eq!(all.len(), super::super::MAX_ROWS);
        assert_eq!(all[0], "item 0");
        assert_eq!(ranked(entries.iter(), "target", String::as_str).next().unwrap(), "target");
    }

    #[test]
    fn clipboard_entries() {
        let f = HashMap::new();
        let clips = vec!["12\thello world".to_string(), "11\t[[ binary data 3 KiB png 64x64 ]]".to_string()];
        let s = src(&clips, &[], &f);
        let r = query(";", &s);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].name.as_str(), r[0].kind.as_str()), ("hello world", "#12"));
        assert!(!is_image(&clips[0]) && is_image(&clips[1]));
        let r = query(";wrld", &s);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn emoji_entries() {
        let f = HashMap::new();
        let all = emojis();
        assert!(all.len() > 100, "{}", all.len());
        let r = query(":grinning face", &src(&[], &all, &f));
        assert_eq!(r[0].kind, "Emoji");
        assert!(matches!(&r[0].icon, Icon::Text(e) if e == "😀"));
        assert!(r[0].name.starts_with("grinning face"));
    }

    #[test]
    fn window_prefix_matches_open_windows() {
        let f = HashMap::new();
        let wins = vec![
            WinEntry { id: 10, title: "Cargo.toml — nvim".into(), app_id: "kitty".into(), workspace: "2".into(), icon: None },
            WinEntry { id: 20, title: "YouTube".into(), app_id: "vivaldi".into(), workspace: "1".into(), icon: None },
        ];
        let mut s = src(&[], &[], &f);
        s.windows = &wins;
        let r = query("@nvim", &s);
        assert_eq!(r.len(), 1);
        assert!(matches!(r[0].run, Run::FocusWindow(10)));
        assert!(matches!(query("cargo", &s)[0].run, Run::FocusWindow(10)));
        assert!(matches!(query("нщгегиу", &s)[0].run, Run::FocusWindow(20)));
        assert!(query(">cargo", &s).is_empty());
        assert!(matches!(&query("$сфкпщ", &s)[0].run, Run::Shell(cmd) if cmd == "сфкпщ"));
    }

    #[test]
    fn keyboard_layout_matching_is_bidirectional_and_does_not_mangle_mixed_words() {
        assert_eq!(other_layout(&prepare_needle("ашкуащч")), Some(prepare_needle("firefox")));
        assert_eq!(other_layout(&prepare_needle("ghbdtn")), Some(prepare_needle("привет")));
        assert!(other_layout(&prepare_needle("Miku музыка")).is_none());
    }

    #[test]
    fn fuzzy_prefers_tight_matches() {
        assert!(fuzzy("fire", "Firefox") > fuzzy("fire", "File Roller and more e"));
        assert!(fuzzy("ffx", "Firefox").is_some());
        assert!(fuzzy("xyz", "Firefox").is_none());
        assert_eq!(fuzzy("", "x"), Some(0));
    }

    #[test]
    fn clipboard_names_drop_nul() {
        let f = HashMap::new();
        let clips = vec!["7\th\0t\0t\0p\0".to_string()];
        let items = query(";", &src(&clips, &[], &f));
        assert_eq!(items[0].name, "http");
        assert_eq!(items[0].clip.as_deref(), Some("7\th\0t\0t\0p\0"));
    }

    #[test]
    fn highlight_marks_letters_in_order() {
        assert_eq!(highlight("a&b", "b", "#f00"), "a&amp;<u><span foreground=\"#f00\">b</span></u>");
        assert_eq!(highlight("abc", "", "#f00"), "abc");
        assert_eq!(clean_any_prefix(";foo"), "foo");
        assert_eq!(active_prefix("@kitty"), Some("@"));
    }
}
