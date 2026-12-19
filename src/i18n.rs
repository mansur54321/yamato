//! Interface language. The text in the source is English; `po/<lang>.po` holds
//! the translations and is compiled into the binary. `language` under
//! `[general]` in config.toml names one, and without it the locale decides
//! (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`). The choice is made once, at start.
//!
//! - `t!("Text")` is the translated text, `t!("Volume {}%", n)` fills each `{}`
//!   in order (`{0}`, `{1}` pick an argument by position).
//! - `tn!(n, "{} task", "{} tasks")` picks the plural form for `n` and fills
//!   the first `{}` with it.
//! - `tc!("context", "Text")` is for a short word whose translation depends on
//!   where it is shown.
//! - `m!("Text")` only marks text in a constant; pass it to [`tr`] when shown.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

/// Every translation the binary carries.
const CATALOGS: &[(&str, &str)] = &[("ru", include_str!("../po/ru.po"))];

/// Between a context and its text in a catalog key, as in gettext's `.mo`.
const CONTEXT: char = '\u{4}';

#[macro_export]
macro_rules! t {
    ($msg:literal) => {
        $crate::i18n::tr($msg)
    };
    ($msg:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::tr($msg), &[$(&$arg as &dyn ::std::fmt::Display),+])
    };
}

#[macro_export]
macro_rules! tc {
    ($ctx:literal, $msg:literal) => {
        $crate::i18n::tr_ctx($ctx, $msg)
    };
    ($ctx:literal, $msg:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::tr_ctx($ctx, $msg), &[$(&$arg as &dyn ::std::fmt::Display),+])
    };
}

#[macro_export]
macro_rules! tn {
    ($n:expr, $one:literal, $other:literal $(, $arg:expr)* $(,)?) => {{
        let n = $n;
        $crate::i18n::fill(
            $crate::i18n::tr_n($one, $other, n as u64),
            &[&n as &dyn ::std::fmt::Display $(, &$arg as &dyn ::std::fmt::Display)*],
        )
    }};
}

#[macro_export]
macro_rules! m {
    ($msg:literal) => {
        $msg
    };
}

struct Catalog {
    lang: &'static str,
    /// Key: the text, or context + `CONTEXT` + text. Value: one form, or every plural form.
    text: HashMap<String, Vec<&'static str>>,
}

/// The catalog for `lang` ("ru", "ru_RU.UTF-8", "ru-RU"), parsed on first use.
fn catalog(lang: &str) -> Option<&'static Catalog> {
    static PARSED: OnceLock<Vec<Catalog>> = OnceLock::new();
    let code = lang.split(['_', '-', '.', '@']).next().unwrap_or("").to_ascii_lowercase();
    PARSED
        .get_or_init(|| {
            CATALOGS
                .iter()
                .map(|(lang, po)| Catalog { lang, text: parse(po).into_iter().collect() })
                .collect()
        })
        .iter()
        .find(|c| c.lang == code)
}

#[cfg(not(test))]
fn active() -> Option<&'static Catalog> {
    static ACTIVE: OnceLock<Option<&'static Catalog>> = OnceLock::new();
    *ACTIVE.get_or_init(|| catalog(&configured()))
}

#[cfg(test)]
thread_local! {
    static TEST_LANG: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// Tests read English unless they ask for a language with [`with_lang`].
#[cfg(test)]
fn active() -> Option<&'static Catalog> {
    catalog(TEST_LANG.with(std::cell::Cell::get))
}

/// Runs `f` with the interface in `lang` on this thread.
#[cfg(test)]
pub fn with_lang<T>(lang: &'static str, f: impl FnOnce() -> T) -> T {
    let before = TEST_LANG.with(|l| l.replace(lang));
    let out = f();
    TEST_LANG.with(|l| l.set(before));
    out
}

#[cfg(not(test))]
fn configured() -> String {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct General {
        language: String,
    }
    let language = crate::config::section_fresh::<General>("general").language;
    if language.is_empty() || language == "auto" { from_env(|name| std::env::var(name).ok()) } else { language }
}

/// The locale's language, in gettext's order of precedence.
fn from_env(var: impl Fn(&str) -> Option<String>) -> String {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).unwrap_or_default();
    if matches!(locale.as_str(), "" | "C" | "POSIX") {
        return String::new();
    }
    // LANGUAGE is a colon-separated list and only counts outside the C locale.
    set("LANGUAGE").and_then(|list| list.split(':').next().map(str::to_owned)).unwrap_or(locale)
}

/// The two-letter code of the language in use, "en" for the source text.
pub fn lang() -> &'static str {
    active().map_or("en", |c| c.lang)
}

/// `msg` in the interface language, or `msg` itself when there is no translation.
pub fn tr(msg: &str) -> &str {
    match active().and_then(|c| c.text.get(msg)) {
        Some(forms) if !forms[0].is_empty() => forms[0],
        _ => msg,
    }
}

/// As [`tr`], for text whose translation depends on `ctx`.
pub fn tr_ctx<'a>(ctx: &str, msg: &'a str) -> &'a str {
    match active().and_then(|c| c.text.get(&format!("{ctx}{CONTEXT}{msg}"))) {
        Some(forms) if !forms[0].is_empty() => forms[0],
        _ => msg,
    }
}

/// The plural form for `n`: `one` or `other` in English, the catalog's form otherwise.
pub fn tr_n<'a>(one: &'a str, other: &'a str, n: u64) -> &'a str {
    let english = if n == 1 { one } else { other };
    let Some(catalog) = active() else { return english };
    match catalog.text.get(one) {
        Some(forms) => forms.get(plural(catalog.lang, n)).copied().filter(|s| !s.is_empty()).unwrap_or(english),
        None => english,
    }
}

/// Which of a language's plural forms goes with `n`.
fn plural(lang: &str, n: u64) -> usize {
    match lang {
        "ru" | "uk" | "be" => match (n % 10, n % 100) {
            (1, r) if r != 11 => 0,
            (2..=4, r) if !(12..=14).contains(&r) => 1,
            _ => 2,
        },
        "ja" | "zh" | "ko" => 0,
        _ => usize::from(n != 1),
    }
}

/// `template` with `{}` replaced by the arguments in order and `{N}` by argument N.
/// `{{` and `}}` are literal braces.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(template.len() + 16 * args.len());
    let mut next = 0;
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
        } else if let Some(end) = tail.find('}').filter(|_| tail.starts_with('{')) {
            let index = match &tail[1..end] {
                "" => {
                    next += 1;
                    Some(next - 1)
                }
                digits => digits.parse().ok(),
            };
            match index.and_then(|i| args.get(i)) {
                Some(arg) => write!(out, "{arg}").unwrap(),
                None => out.push_str(&tail[..=end]),
            }
            rest = &tail[end + 1..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The entries of a `.po` file: `msgctxt`, `msgid`, `msgid_plural`, `msgstr` and
/// `msgstr[N]`, each with continuation lines. The header entry (empty `msgid`) is skipped.
fn parse(po: &'static str) -> Vec<(String, Vec<&'static str>)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Field {
        None,
        Context,
        Id,
        Plural,
        Text(usize),
    }
    let mut entries = Vec::new();
    let (mut context, mut id, mut forms) = (String::new(), String::new(), Vec::<String>::new());
    let mut field = Field::None;
    let mut flush = |context: &mut String, id: &mut String, forms: &mut Vec<String>| {
        if !id.is_empty() && !forms.is_empty() {
            let key = if context.is_empty() { id.clone() } else { format!("{context}{CONTEXT}{id}") };
            let leaked = forms.drain(..).map(|s| &*s.leak()).collect();
            entries.push((key, leaked));
        }
        context.clear();
        id.clear();
        forms.clear();
    };
    for line in po.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, quoted) = match line.strip_prefix('"') {
            Some(_) => ("", line),
            None => line.split_once(' ').unwrap_or((line, "")),
        };
        let text = unquote(quoted.trim());
        match keyword {
            "" => match field {
                Field::Context => context.push_str(&text),
                Field::Id => id.push_str(&text),
                Field::Text(n) if n < forms.len() => forms[n].push_str(&text),
                _ => {}
            },
            "msgctxt" => {
                flush(&mut context, &mut id, &mut forms);
                context = text;
                field = Field::Context;
            }
            "msgid" => {
                if field != Field::Context {
                    flush(&mut context, &mut id, &mut forms);
                }
                id = text;
                field = Field::Id;
            }
            "msgid_plural" => field = Field::Plural,
            "msgstr" => {
                forms.push(text);
                field = Field::Text(0);
            }
            _ => match keyword.strip_prefix("msgstr[").and_then(|k| k.strip_suffix(']')).and_then(|n| n.parse().ok()) {
                Some(n) => {
                    forms.resize(n + 1, String::new());
                    forms[n] = text;
                    field = Field::Text(n);
                }
                None => field = Field::None,
            },
        }
    }
    flush(&mut context, &mut id, &mut forms);
    entries
}

/// The contents of a quoted `.po` string with its escapes resolved.
fn unquote(quoted: &str) -> String {
    let inner = quoted.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(quoted);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_takes_arguments_in_order_and_by_position() {
        assert_eq!(fill("{} of {}", &[&1, &"two"]), "1 of two");
        assert_eq!(fill("{1} · {0}", &[&"a", &"b"]), "b · a");
        assert_eq!(fill("100% {{x}} {}", &[&7]), "100% {x} 7");
        assert_eq!(fill("{} {} {}", &[&1]), "1 {} {}");
        assert_eq!(fill("open { and }", &[&1]), "open { and }");
    }

    #[test]
    fn po_entries_with_context_plurals_and_continuations() {
        let entries: HashMap<_, _> = parse(
            r#"
msgid ""
msgstr "Language: ru\n"

# a comment
msgid "Close"
msgstr "Закрыть"

msgctxt "noun"
msgid "Open"
msgstr "Открыто"

msgid "{} task"
msgid_plural "{} tasks"
msgstr[0] "{} задача"
msgstr[1] "{} задачи"
msgstr[2] "{} задач"

msgid "two "
"lines\n"
msgstr "две "
"строки\n \"так\""
"#,
        )
        .into_iter()
        .collect();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries["Close"], ["Закрыть"]);
        assert_eq!(entries["noun\u{4}Open"], ["Открыто"]);
        assert_eq!(entries["{} task"], ["{} задача", "{} задачи", "{} задач"]);
        assert_eq!(entries["two lines\n"], ["две строки\n \"так\""]);
    }

    #[test]
    fn russian_plural_forms() {
        let form = |n| plural("ru", n);
        assert_eq!([form(1), form(21), form(101)], [0, 0, 0]);
        assert_eq!([form(2), form(4), form(23)], [1, 1, 1]);
        assert_eq!([form(0), form(5), form(11), form(12), form(14), form(111)], [2; 6]);
        assert_eq!([plural("en", 1), plural("en", 0), plural("en", 2)], [0, 1, 1]);
    }

    #[test]
    fn locale_precedence() {
        let env = |pairs: &'static [(&str, &str)]| {
            from_env(move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned()))
        };
        assert_eq!(env(&[("LANG", "ru_RU.UTF-8")]), "ru_RU.UTF-8");
        assert_eq!(env(&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "ru_RU.UTF-8")]), "ru_RU.UTF-8");
        assert_eq!(env(&[("LANG", "ru_RU.UTF-8"), ("LC_ALL", "C")]), "");
        assert_eq!(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "ru:en")]), "ru");
        assert_eq!(env(&[("LANGUAGE", "ru")]), "");
        assert!(catalog("ru_RU.UTF-8").is_some() && catalog("ru-RU").is_some() && catalog("en_US.UTF-8").is_none());
    }

    #[test]
    fn untranslated_text_stays_english() {
        assert_eq!(tr("no such text anywhere"), "no such text anywhere");
        assert_eq!(with_lang("ru", || tr("no such text anywhere")), "no such text anywhere");
        assert_eq!(with_lang("ru", || tn!(5, "{} zorp", "{} zorps")), "5 zorps");
        assert_eq!(lang(), "en");
        assert_eq!(with_lang("ru", lang), "ru");
    }

    /// The string literals that follow each `t!(`, `tc!(`, `tn!(` and `m!(` in `source`.
    fn marked(source: &str) -> Vec<(String, Vec<String>)> {
        let mut found = Vec::new();
        let bytes = source.as_bytes();
        for name in ["tc", "tn", "t", "m"] {
            let call = format!("{name}!(");
            let mut from = 0;
            while let Some(at) = source[from..].find(&call) {
                let start = from + at;
                from = start + call.len();
                if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
                    continue;
                }
                let mut literals = Vec::new();
                let mut rest = source[from..].trim_start();
                // `tn!(n, "one", "other")`: the count comes first.
                if name == "tn" {
                    rest = rest.split_once(',').map_or("", |(_, r)| r).trim_start();
                }
                let wanted = if name == "t" || name == "m" { 1 } else { 2 };
                while literals.len() < wanted {
                    let Some(body) = rest.strip_prefix('"') else { break };
                    let mut text = String::new();
                    let mut chars = body.char_indices();
                    let mut end = None;
                    while let Some((i, c)) = chars.next() {
                        match c {
                            '"' => {
                                end = Some(i);
                                break;
                            }
                            '\\' => match chars.next().map(|(_, c)| c) {
                                Some('n') => text.push('\n'),
                                Some('t') => text.push('\t'),
                                Some('u') => {
                                    let hex: String =
                                        chars.by_ref().map(|(_, c)| c).skip(1).take_while(|c| *c != '}').collect();
                                    text.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                                }
                                Some('\n') => {
                                    // A line continuation swallows the next line's indent.
                                    let skip = chars.clone().take_while(|(_, c)| c.is_whitespace()).count();
                                    chars.nth(skip.saturating_sub(1));
                                }
                                Some(other) => text.push(other),
                                None => {}
                            },
                            c => text.push(c),
                        }
                    }
                    let Some(end) = end else { break };
                    literals.push(text);
                    rest = body[end + 1..].trim_start().strip_prefix(',').unwrap_or("").trim_start();
                }
                if literals.len() == wanted {
                    found.push((name.to_owned(), literals));
                }
            }
        }
        found
    }

    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") {
                out.push(path);
            }
        }
    }

    /// Every marked text has a translation in every catalog, and no catalog
    /// keeps text the source no longer has.
    #[test]
    fn catalogs_cover_the_source() {
        let mut files = Vec::new();
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut keys = std::collections::BTreeSet::new();
        for file in &files {
            for (name, literals) in marked(&std::fs::read_to_string(file).unwrap()) {
                keys.insert(match name.as_str() {
                    "tc" => format!("{}{CONTEXT}{}", literals[0], literals[1]),
                    _ => literals[0].clone(),
                });
            }
        }
        // The bundled wallpapers: "Title - source id.ext", the title shown in the gallery.
        let styles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("styles");
        for style in std::fs::read_dir(styles).unwrap().flatten() {
            for wall in std::fs::read_dir(style.path().join("walls")).into_iter().flatten().flatten() {
                if let Some((title, _)) = wall.file_name().to_string_lossy().split_once(" - ") {
                    keys.insert(format!("wallpaper{CONTEXT}{title}"));
                }
            }
        }
        // The shortcut titles of the packaged niri files, shown on the shortcuts sheet.
        let niri = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("session/niri");
        for file in ["yamato.kdl", "config.kdl"] {
            let text = std::fs::read_to_string(niri.join(file)).unwrap();
            for part in text.split("hotkey-overlay-title=\"").skip(1) {
                keys.insert(format!("shortcut{CONTEXT}{}", part.split('"').next().unwrap()));
            }
        }
        for (lang, _) in CATALOGS {
            let catalog = catalog(lang).unwrap();
            let missing: Vec<_> = keys.iter().filter(|k| !catalog.text.contains_key(*k)).collect();
            assert!(missing.is_empty(), "po/{lang}.po lacks {} texts: {missing:#?}", missing.len());
            let stale: Vec<_> = catalog.text.keys().filter(|k| !keys.contains(*k)).collect();
            assert!(stale.is_empty(), "po/{lang}.po has {} texts the source lost: {stale:#?}", stale.len());
        }
    }

    /// A translation fills the same arguments as its source text.
    #[test]
    fn translations_keep_the_placeholders() {
        let holes = |s: &str| {
            let mut found = Vec::new();
            let mut rest = s;
            while let Some(at) = rest.find('{') {
                let tail = &rest[at..];
                if let Some(stripped) = tail.strip_prefix("{{") {
                    rest = stripped;
                } else if let Some(end) = tail.find('}') {
                    found.push(tail[..=end].to_owned());
                    rest = &tail[end + 1..];
                } else {
                    break;
                }
            }
            found.sort();
            found
        };
        for (lang, _) in CATALOGS {
            for (key, forms) in &catalog(lang).unwrap().text {
                let id = key.rsplit(CONTEXT).next().unwrap();
                for form in forms.iter().filter(|f| !f.is_empty()) {
                    assert_eq!(holes(id), holes(form), "po/{lang}.po: `{id}` → `{form}`");
                }
            }
        }
    }
}
