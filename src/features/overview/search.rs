//! What the overview's search finds, as in quickshell ii's LauncherSearch: the
//! prefix picks the source (`;` clipboard, `:` emoji), otherwise apps come after
//! the prefix's own result (`=`/digit math, `$` command, `?` web), then the `/`
//! actions, then the default command, math and web results.

use gtk::{gio, prelude::*};

pub const ACTION: &str = "/";
pub const APP: &str = ">";
pub const CLIPBOARD: &str = ";";
pub const EMOJIS: &str = ":";
pub const MATH: &str = "=";
pub const SHELL: &str = "$";
pub const WEB: &str = "?";
const PREFIXES: [&str; 7] = [ACTION, APP, CLIPBOARD, EMOJIS, MATH, SHELL, WEB];

pub const ENGINE: &str = "https://www.google.com/search?q=";
pub const EXCLUDED_SITES: [&str; 1] = ["quora.com"];
pub const TERMINAL: &str = "kitty -1";

/// ii's built-in `/` actions, in its order. `superpaste` is left out: it types
/// Ctrl+V through ydotool.
pub const ACTIONS: [&str; 7] = ["accentcolor", "dark", "konachanwallpaper", "light", "todo", "wallpaper", "wipeclipboard"];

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
    /// A desktop entry, and whether it wants a terminal.
    App(gio::AppInfo, bool),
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

pub struct App {
    pub info: gio::AppInfo,
    pub name: String,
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
            // gio's AppInfo has no Terminal key or desktop actions; read them from the file.
            let file = info.id().and_then(|id| {
                let key = gtk::glib::KeyFile::new();
                key.load_from_data_dirs(format!("applications/{id}"), gtk::glib::KeyFileFlags::NONE).ok()?;
                Some(key)
            });
            let (mut terminal, mut actions) = (false, Vec::new());
            if let Some(key) = file {
                terminal = key.boolean("Desktop Entry", "Terminal").unwrap_or(false);
                for a in key.string_list("Desktop Entry", "Actions").unwrap_or_default().iter().take(4) {
                    let group = format!("Desktop Action {a}");
                    if let (Ok(name), Ok(exec)) = (key.locale_string(&group, "Name", None), key.string(&group, "Exec")) {
                        actions.push((name.to_string(), strip_field_codes(&exec)));
                    }
                }
            }
            App { name: info.name().to_string(), info, terminal, actions }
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
    pub clips: &'a [String],
    pub emojis: &'a [&'static str],
    pub math: &'a str,
    /// User scripts: (action name, path).
    pub scripts: &'a [(String, String)],
}

pub fn clean_prefix<'a>(query: &'a str, prefix: &str) -> &'a str {
    query.strip_prefix(prefix).unwrap_or(query)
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
                    Sub { name: "Copy".into(), icon: Icon::Material("content_copy"), run: Run::Clip(line.clone()) },
                    Sub { name: "Delete".into(), icon: Icon::Material("delete"), run: Run::ClipDelete(line.clone()) },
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

    let mut math = Item::new(src.math, "Math result", "Copy", Icon::Material("calculate"), Run::Copy(src.math.into()));
    math.mono = true;
    let command_line = clean_prefix(query, SHELL).replace("file://", "");
    let run = if query.starts_with("sudo") {
        format!("{TERMINAL} fish -C '{}'", command_line.replace('\'', r"'\''"))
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
    if starts_number || starts_math {
        out.push(math.clone());
    } else if starts_shell {
        out.push(command.clone());
    } else if starts_web {
        out.push(web.clone());
    }

    out.extend(ranked(src.apps.iter(), clean_prefix(query, APP), |a| a.name.as_str()).map(app_item));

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
    if !starts_number && !starts_math && wants_math(query) {
        out.push(math);
    }
    if !starts_web {
        out.push(web);
    }
    out
}

fn app_item(app: &App) -> Item {
    let icon = app.info.icon().map(Icon::System).unwrap_or(Icon::Material("apps"));
    let mut item = Item::new(app.name.clone(), "App", "Open", icon, Run::App(app.info.clone(), app.terminal));
    item.actions = app
        .actions
        .iter()
        .map(|(name, exec)| Sub { name: name.clone(), icon: Icon::Material("video_settings"), run: Run::Shell(exec.clone()) })
        .collect();
    item
}

/// Items matching `needle`, best first; all of them, in order, for an empty one.
fn ranked<'a, T>(items: impl Iterator<Item = &'a T>, needle: &str, key: impl Fn(&T) -> &str) -> impl Iterator<Item = &'a T>
where
    T: 'a + ?Sized,
{
    let mut scored: Vec<(i64, &T)> = items.filter_map(|t| fuzzy(needle, key(t)).map(|s| (s, t))).collect();
    scored.sort_by_key(|(s, _)| -s);
    scored.into_iter().map(|(_, t)| t)
}

/// A fuzzysort-like score: `None` when `needle` is not a subsequence of `hay`
/// (case-insensitive); contiguous runs, word starts and early matches score higher.
pub fn fuzzy(needle: &str, hay: &str) -> Option<i64> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect();
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = hay.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0i64;
    let mut at = 0usize;
    let mut last: Option<usize> = None;
    for &c in &needle {
        let i = (at..hay.len()).find(|&i| hay[i] == c)?;
        let word_start = i == 0 || !hay[i - 1].is_alphanumeric();
        score += match last {
            Some(l) if l + 1 == i => 10,
            _ if word_start => 8,
            Some(l) => -((i - l) as i64).min(10),
            None => -(i as i64).min(20),
        };
        last = Some(i);
        at = i + 1;
    }
    Some(score * 100 - hay.len() as i64)
}

/// The name with the query's letters underlined in order, as ii marks them.
pub fn highlight(name: &str, query: &str, color: &str) -> String {
    let escape = |s: &str| gtk::glib::markup_escape_text(s).to_string();
    if query.is_empty() || name == query {
        return escape(name);
    }
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut qi = 0;
    let mut out = String::new();
    for ch in name.chars() {
        let lower: Vec<char> = ch.to_lowercase().collect();
        if qi < q.len() && lower.first() == Some(&q[qi]) {
            out.push_str(&format!("<u><span foreground=\"{color}\">{}</span></u>", escape(&ch.to_string())));
            qi += 1;
        } else {
            out.push_str(&escape(&ch.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src<'a>(clips: &'a [String], emojis: &'a [&'static str]) -> Sources<'a> {
        Sources { apps: &[], clips, emojis, math: "4", scripts: &[] }
    }

    fn kinds(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.kind.clone()).collect()
    }

    #[test]
    fn prefixes_pick_the_first_result() {
        let s = src(&[], &[]);
        assert_eq!(kinds(&query("2+2", &s)), ["Math result", "Command", "Web search"]);
        assert_eq!(kinds(&query("=2+2", &s)), ["Math result", "Command", "Web search"]);
        assert_eq!(kinds(&query("$ls", &s)), ["Command", "Web search"]);
        assert_eq!(kinds(&query("?rust", &s)), ["Web search", "Command"]);
        assert_eq!(kinds(&query("hello", &s)), ["Command", "Web search"]);
        assert_eq!(kinds(&query("tax 15%", &s)), ["Command", "Math result", "Web search"]);
        assert!(query("", &s).is_empty());
    }

    #[test]
    fn default_results_read_like_ii() {
        let s = src(&[], &[]);
        let r = query("$echo hi", &s);
        assert_eq!(r[0].name, "echo hi");
        let r = query("?rust gtk", &s);
        assert_eq!(r[0].name, "rust gtk");
        assert!(matches!(&r[0].run, Run::Url(u) if u == "https://www.google.com/search?q=rust gtk -site:quora.com"));
        let r = query("sudo pacman -Syu", &s);
        assert!(matches!(&r[0].run, Run::Shell(c) if c == "kitty -1 fish -C 'sudo pacman -Syu'"));
    }

    #[test]
    fn actions_match_by_prefix_both_ways() {
        let s = src(&[], &[]);
        let r = query("/d", &s);
        assert_eq!(r[0].name, "/dark");
        let r = query("/todo buy milk", &s);
        assert_eq!(r[0].name, "/todo buy milk");
        assert!(matches!(&r[0].run, Run::Action(a, args) if a == "todo" && args == "buy milk"));
        assert!(query("dark", &s).iter().all(|i| i.kind != "Action"));
    }

    #[test]
    fn clipboard_entries() {
        let clips = vec!["12\thello world".to_string(), "11\t[[ binary data 3 KiB png 64x64 ]]".to_string()];
        let s = src(&clips, &[]);
        let r = query(";", &s);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].name.as_str(), r[0].kind.as_str()), ("hello world", "#12"));
        assert!(!is_image(&clips[0]) && is_image(&clips[1]));
        let r = query(";wrld", &s);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn emoji_entries() {
        let all = emojis();
        assert!(all.len() > 100, "{}", all.len());
        let r = query(":grinning face", &src(&[], &all));
        assert_eq!(r[0].kind, "Emoji");
        assert!(matches!(&r[0].icon, Icon::Text(e) if e == "😀"));
        assert!(r[0].name.starts_with("grinning face"));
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
        let clips = vec!["7\th\0t\0t\0p\0".to_string()];
        let items = query(";", &src(&clips, &[]));
        assert_eq!(items[0].name, "http");
        assert_eq!(items[0].clip.as_deref(), Some("7\th\0t\0t\0p\0"));
    }

    #[test]
    fn highlight_marks_letters_in_order() {
        assert_eq!(highlight("a&b", "b", "#f00"), "a&amp;<u><span foreground=\"#f00\">b</span></u>");
        assert_eq!(highlight("abc", "", "#f00"), "abc");
        assert_eq!(clean_any_prefix(";foo"), "foo");
    }
}
