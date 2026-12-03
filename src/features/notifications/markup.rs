//! Body markup as clients send it, reduced to what both the notification spec and
//! a GtkLabel understand: `<b> <i> <u> <a href>`. Everything else is escaped, and
//! `plain` is the fallback for the rare body Pango still rejects.

use gtk::pango;

/// Longer bodies are cut; a card shows four lines anyway.
const MAX_BODY: usize = 8 * 1024;
/// A `<` without a `>` this close is text, not a tag.
const MAX_TAG: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    B,
    I,
    U,
    A,
}

impl Tag {
    fn name(self) -> &'static str {
        match self {
            Tag::B => "b",
            Tag::I => "i",
            Tag::U => "u",
            Tag::A => "a",
        }
    }
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    Char(char),
    /// A well-formed entity: its source text and the character it stands for.
    Entity(&'a str, char),
    /// `<a>` carries its href only when the scheme is allowed.
    Open(Tag, Option<String>),
    Close(Tag),
    Break,
    Alt(String),
}

/// Safe Pango markup for a GtkLabel. Unknown tags show up as literal text, links
/// keep only http(s) and mailto targets, and every tag is balanced.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_BODY) + 16);
    let mut open: Vec<Tag> = Vec::new();
    // `<a>` tags that were dropped (bad scheme, nested), so their `</a>` is too.
    let mut dropped_links = 0usize;
    for token in tokens(cap(input, MAX_BODY)) {
        match token {
            Token::Char(c) => push_escaped(&mut out, c),
            Token::Entity(raw, _) => out.push_str(raw),
            Token::Break => out.push('\n'),
            Token::Alt(alt) => alt.chars().for_each(|c| push_escaped(&mut out, c)),
            Token::Open(Tag::A, href) => match href {
                Some(href) if !open.contains(&Tag::A) => {
                    out.push_str("<a href=\"");
                    href.chars().for_each(|c| push_escaped(&mut out, c));
                    out.push_str("\">");
                    open.push(Tag::A);
                }
                _ => dropped_links += 1,
            },
            Token::Close(Tag::A) if dropped_links > 0 => dropped_links -= 1,
            Token::Open(tag, _) => {
                out.push('<');
                out.push_str(tag.name());
                out.push('>');
                open.push(tag);
            }
            Token::Close(tag) => {
                let Some(pos) = open.iter().rposition(|&t| t == tag) else { continue };
                for t in open.drain(pos..).rev() {
                    close(&mut out, t);
                }
            }
        }
    }
    for t in open.into_iter().rev() {
        close(&mut out, t);
    }
    out
}

/// Whether Pango accepts the markup. Pango has no `<a>` (GtkLabel handles links
/// itself), so links are checked as plain spans.
pub fn is_valid(markup: &str) -> bool {
    let mut spans = String::with_capacity(markup.len());
    let mut rest = markup;
    while let Some(start) = rest.find("<a href=\"") {
        spans.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find("\">") else { return false };
        spans.push_str("<span>");
        rest = &rest[end + 2..];
    }
    spans.push_str(rest);
    pango::parse_markup(&spans.replace("</a>", "</span>"), '\0').is_ok()
}

/// The text without any markup, for labels that do not use markup.
pub fn plain(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_BODY));
    for token in tokens(cap(input, MAX_BODY)) {
        match token {
            Token::Char(c) | Token::Entity(_, c) => out.push(c),
            Token::Break => out.push('\n'),
            Token::Alt(alt) => out.push_str(&alt),
            Token::Open(..) | Token::Close(_) => {}
        }
    }
    out
}

/// Plain single-field text (summary, app name): control characters dropped, capped.
pub fn clean(input: &str, max: usize) -> String {
    cap(input, max)
        .chars()
        .filter(|&c| !c.is_control() || c == '\n')
        .collect()
}

fn cap(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn close(out: &mut String, tag: Tag) {
    out.push_str("</");
    out.push_str(tag.name());
    out.push('>');
}

fn push_escaped(out: &mut String, c: char) {
    match c {
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '&' => out.push_str("&amp;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&apos;"),
        _ => out.push(c),
    }
}

fn tokens(input: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = input;
    std::iter::from_fn(move || {
        loop {
            let c = rest.chars().next()?;
            if c == '<'
                && let Some((token, len)) = tag(rest)
            {
                rest = &rest[len..];
                if let Some(token) = token {
                    return Some(token);
                }
                continue;
            }
            if c == '&'
                && let Some((decoded, len)) = entity(rest)
            {
                let raw = &rest[..len];
                rest = &rest[len..];
                return Some(Token::Entity(raw, decoded));
            }
            rest = &rest[c.len_utf8()..];
            if c.is_control() && c != '\n' && c != '\t' {
                continue;
            }
            return Some(Token::Char(c));
        }
    })
}

/// A recognised tag at the start of `s` and its length. `Some((None, len))` is a
/// tag that disappears (`</br>`, `<img>` without alt); `None` means `<` is text.
fn tag(s: &str) -> Option<(Option<Token<'_>>, usize)> {
    let end = cap(s, MAX_TAG).find('>')?;
    let inner = &s[1..end];
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let name_len = inner
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(inner.len());
    let (name, attrs) = inner.split_at(name_len);
    if !attrs.is_empty() && !attrs.starts_with(char::is_whitespace) {
        return None;
    }
    let token = match (name.to_ascii_lowercase().as_str(), closing) {
        ("b", false) => Token::Open(Tag::B, None),
        ("i", false) => Token::Open(Tag::I, None),
        ("u", false) => Token::Open(Tag::U, None),
        ("a", false) => Token::Open(Tag::A, attr(attrs, "href").filter(|h| allowed_link(h))),
        ("b", true) => Token::Close(Tag::B),
        ("i", true) => Token::Close(Tag::I),
        ("u", true) => Token::Close(Tag::U),
        ("a", true) => Token::Close(Tag::A),
        ("br", false) => Token::Break,
        ("br", true) => return Some((None, end + 1)),
        ("img", false) => {
            let alt = attr(attrs, "alt").filter(|a| !a.is_empty());
            return Some((alt.map(Token::Alt), end + 1));
        }
        _ => return None,
    };
    Some((Some(token), end + 1))
}

/// The entity-decoded value of attribute `name` (quoted or bare).
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs.trim_start();
    while !rest.is_empty() {
        let key_len = rest
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(rest.len());
        let key = &rest[..key_len];
        rest = rest[key_len..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let (v, tail) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let body = &after[1..];
                    let close = body.find(q)?;
                    (&body[..close], &body[close + 1..])
                }
                _ => after.split_at(after.find(char::is_whitespace).unwrap_or(after.len())),
            };
            value = v;
            rest = tail.trim_start();
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(plain(value));
        }
    }
    None
}

fn allowed_link(href: &str) -> bool {
    let lower = href.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p))
}

/// A well-formed entity at the start of `s`: the character and the length.
fn entity(s: &str) -> Option<(char, usize)> {
    let end = cap(s, 12).find(';')?;
    let name = &s[1..end];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code).filter(|&c| xml_char(c))?
        }
    };
    Some((c, end + 1))
}

/// The XML `Char` production minus the control characters a label would draw as boxes.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n') || (c >= ' ' && !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
}

/// The first `lines` lines of `text` (markup when `markup`), with "…" when more
/// follow. A label's line limit counts per paragraph, so a message of thirty short
/// lines would otherwise show all thirty. Tags still open at the cut are closed;
/// sanitized markup has raw `<` only in tags.
pub fn first_lines(text: &str, lines: usize, markup: bool) -> String {
    let mut open: Vec<&str> = Vec::new();
    let mut seen = 0;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '<' if markup => {
                let Some(len) = text[i..].find('>') else { break };
                let tag = &text[i + 1..i + len];
                if let Some(name) = tag.strip_prefix('/') {
                    if open.last() == Some(&name.trim()) {
                        open.pop();
                    }
                } else {
                    open.push(tag.split_whitespace().next().unwrap_or(""));
                }
                // Skip to the '>'.
                chars.nth(text[i + 1..i + len + 1].chars().count() - 1);
            }
            '\n' => {
                seen += 1;
                if seen == lines {
                    let mut out = text[..i].trim_end().to_owned();
                    out.push('…');
                    for name in open.iter().rev() {
                        out.push_str("</");
                        out.push_str(name);
                        out.push('>');
                    }
                    return out;
                }
            }
            _ => {}
        }
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn first_lines_cuts_paragraphs() {
        assert_eq!(first_lines("a\nb\nc", 2, false), "a\nb…");
        assert_eq!(first_lines("a\nb", 2, false), "a\nb");
        assert_eq!(first_lines("<b>a\nb</b>\nc", 1, true), "<b>a…</b>");
        assert_eq!(first_lines("<a href=\"x\">1</a>\n<i>2\n3</i>", 2, true), "<a href=\"x\">1</a>\n<i>2…</i>");
        // A '<' in plain text is not a tag.
        assert_eq!(first_lines("a<b\nc", 1, false), "a<b…");
        assert!(is_valid(&first_lines("<b>a\n<i>b\nc</i></b>", 2, true)));
    }

    use super::*;

    #[test]
    fn keeps_allowed_tags() {
        assert_eq!(sanitize("<b>bold</b> <I>it</I> <u>u</u>"), "<b>bold</b> <i>it</i> <u>u</u>");
        assert_eq!(
            sanitize(r#"see <a href="https://x.org/?a=1&amp;b=2">here</a>"#),
            r#"see <a href="https://x.org/?a=1&amp;b=2">here</a>"#
        );
        assert_eq!(sanitize("<a href='mailto:a@b.c'>m</a>"), r#"<a href="mailto:a@b.c">m</a>"#);
    }

    #[test]
    fn escapes_everything_else() {
        assert_eq!(sanitize("a < b && c > d"), "a &lt; b &amp;&amp; c &gt; d");
        assert_eq!(sanitize("<span color='red'>x</span>"), "&lt;span color=&apos;red&apos;&gt;x&lt;/span&gt;");
        assert_eq!(sanitize("<script>alert(1)</script>"), "&lt;script&gt;alert(1)&lt;/script&gt;");
        assert_eq!(sanitize("<b"), "&lt;b");
        assert_eq!(sanitize("<bogus>"), "&lt;bogus&gt;");
        assert_eq!(sanitize("<b2>"), "&lt;b2&gt;");
        assert_eq!(sanitize("x\u{1}\u{7f}y\tz"), "xy\tz");
    }

    #[test]
    fn entities() {
        assert_eq!(sanitize("&amp; &lt; &#65; &#x42; &nbsp; &#0; &#x1;"), "&amp; &lt; &#65; &#x42; &amp;nbsp; &amp;#0; &amp;#x1;");
        assert_eq!(plain("&amp; &lt;b&gt; &#65;&#x42;"), "& <b> AB");
    }

    #[test]
    fn links_are_filtered() {
        assert_eq!(sanitize(r#"<a href="javascript:x()">click</a>"#), "click");
        assert_eq!(sanitize(r#"<a href="file:///etc/passwd">f</a>"#), "f");
        assert_eq!(sanitize("<a>no href</a>"), "no href");
        assert_eq!(
            sanitize(r#"<a href="http://a">x <a href="http://b">y</a> z</a>"#),
            r#"<a href="http://a">x y z</a>"#
        );
        assert_eq!(sanitize(r#"<a href="http://a/&quot;x">q</a>"#), r#"<a href="http://a/&quot;x">q</a>"#);
    }

    #[test]
    fn balances_tags() {
        assert_eq!(sanitize("<b>open"), "<b>open</b>");
        assert_eq!(sanitize("stray</b> close"), "stray close");
        assert_eq!(sanitize("<b>x<i>y</b>z</i>"), "<b>x<i>y</i></b>z");
        assert_eq!(sanitize("<b><i><u>deep"), "<b><i><u>deep</u></i></b>");
    }

    #[test]
    fn breaks_and_images() {
        assert_eq!(sanitize("a<br>b<br/>c<BR />d</br>"), "a\nb\nc\nd");
        assert_eq!(sanitize(r#"<img src="x.png" alt="a<b">!"#), "a&lt;b!");
        assert_eq!(sanitize(r#"<img src="x.png"/>!"#), "!");
    }

    #[test]
    fn output_is_valid_pango() {
        let nasty = [
            "<b>x<i>y</b>z</i>",
            r#"<a href="https://e.com/a?b=1&c=2">l</a>"#,
            "&#xD800; &#1114112; &bogus; &#;",
            "<<b>>",
            "<a href=\"http://x\"\">x</a>",
            "<b/>",
            "\u{fffe}<u>\u{0}</u>",
        ];
        for input in nasty {
            let markup = sanitize(input);
            assert!(is_valid(&markup), "{input:?} -> {markup:?}");
        }
        assert!(!is_valid("<b>unclosed"));
        assert!(!is_valid("<span foo='x'>"));
    }

    #[test]
    fn caps_on_char_boundary() {
        let long = "я".repeat(MAX_BODY);
        assert_eq!(plain(&long).len(), MAX_BODY);
        assert_eq!(clean("ab\u{1b}[31mc\nd", 64), "ab[31mc\nd");
        assert_eq!(clean("ёжик", 3), "ё");
        let wide = format!("<{}> &{};", "я".repeat(400), "ж".repeat(8));
        assert!(sanitize(&wide).starts_with("&lt;я"));
    }

    #[test]
    fn plain_drops_tags() {
        assert_eq!(plain("<b>Hi</b> <a href='http://x'>there</a><br>new <foo>"), "Hi there\nnew <foo>");
    }
}
