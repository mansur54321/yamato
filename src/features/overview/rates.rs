//! Today's rates for the search's currency converter (`$100`): the National Bank
//! of Kazakhstan's official daily list (about fifty currencies, no key), fetched
//! once a day off the main thread and kept in the cache until the date changes.
//! A rate between two other currencies goes through the tenge.

use std::collections::HashMap;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::features::agenda::net;

const CACHE: &str = "rates.json";
const URL: &str = "https://nationalbank.kz/rss/get_rates.cfm?fdate=";

/// `[search]` in config.toml.
#[derive(Clone, Deserialize, PartialEq)]
#[serde(default)]
struct Config {
    /// The currency amounts are converted to and from: a code, or `auto` for the
    /// locale's.
    currency: String,
    /// The other currencies shown, in this order.
    currencies: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { currency: "auto".into(), currencies: ["USD", "EUR", "CNY"].map(String::from).into() }
    }
}

/// The home currency and the others the converter shows.
pub fn currencies() -> (String, Vec<String>) {
    let config: Config = crate::config::section("search");
    let home = match config.currency.trim().to_ascii_uppercase() {
        code if code.is_empty() || code == "AUTO" => locale_currency().to_owned(),
        code => code,
    };
    (home, config.currencies.iter().map(|c| c.trim().to_ascii_uppercase()).collect())
}

/// The locale's currency (`LC_MONETARY`), US dollars when it names none.
fn locale_currency() -> &'static str {
    static CODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let symbol = std::process::Command::new("locale").arg("int_curr_symbol").output();
        let code = symbol.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
        if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) { code } else { "USD".into() }
    })
}

/// `amount` of `code` as it is written: `$100 USD`, `100 ₸`, `100 PLN`.
pub fn money(code: &str, amount: &str) -> String {
    let before = match code {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "CNY" | "JPY" => "¥",
        "INR" => "₹",
        "KRW" => "₩",
        _ => "",
    };
    let after = match code {
        "KZT" => "₸",
        "RUB" => "₽",
        "UAH" => "₴",
        "TRY" => "₺",
        _ => code,
    };
    if before.is_empty() { format!("{amount} {after}") } else { format!("{before}{amount} {code}") }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Rates {
    /// The day they were fetched for, `dd.mm.yyyy`, as the bank writes it.
    pub date: String,
    /// Tenge for one unit of each currency.
    pub kzt: HashMap<String, f64>,
}

impl Rates {
    /// How many `to` one `from` is worth.
    pub fn rate(&self, from: &str, to: &str) -> Option<f64> {
        let tenge = |code: &str| if code == "KZT" { Some(1.0) } else { self.kzt.get(code).copied().filter(|r| *r > 0.0) };
        Some(tenge(from)? / tenge(to)?)
    }
}

fn today() -> String {
    Local::now().format("%d.%m.%Y").to_string()
}

/// The cached rates when they are today's.
pub fn cached() -> Option<Rates> {
    net::load_cache::<Rates>(CACHE).filter(|r| r.date == today() && complete(r))
}

/// Fetches today's rates (blocking: run it on a worker thread) and caches them.
pub fn fetch() -> Result<Rates, String> {
    let date = today();
    let body = net::agent()
        .get(&format!("{URL}{date}"))
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| net::describe(&e))?;
    let rates = Rates { date, kzt: parse(&body) };
    if !complete(&rates) {
        return Err("the bank's list is empty".into());
    }
    net::save_cache(CACHE, &rates);
    Ok(rates)
}

fn complete(rates: &Rates) -> bool {
    rates.rate("USD", "KZT").is_some()
}

/// `<item><title>USD</title><description>512.34</description><quant>1</quant>…`:
/// tenge per one unit of each code.
fn parse(xml: &str) -> HashMap<String, f64> {
    let tag = |item: &str, name: &str| -> Option<String> {
        let open = format!("<{name}>");
        let start = item.find(&open)? + open.len();
        let end = item[start..].find(&format!("</{name}>"))? + start;
        Some(item[start..end].trim().to_owned())
    };
    xml.split("<item>")
        .skip(1)
        .filter_map(|item| {
            let code = tag(item, "title")?;
            let rate: f64 = tag(item, "description")?.replace(',', ".").parse().ok()?;
            let quant: f64 = tag(item, "quant").and_then(|q| q.parse().ok()).unwrap_or(1.0);
            (quant > 0.0).then(|| (code, rate / quant))
        })
        .collect()
}

/// The amount in a converter query: `$` and a number (`$100`, `$ 1 250,5`).
pub fn amount(query: &str) -> Option<f64> {
    let rest = query.strip_prefix('$')?.trim();
    if rest.is_empty() || !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let digits: String = rest.chars().filter(|c| !c.is_whitespace() && *c != '\u{202f}').collect();
    let value: f64 = digits.replace(',', ".").parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// `1234567.891` -> `1 234 567.89`: thin spaces between thousands, at most two
/// decimals, none for a whole number.
pub fn format(value: f64) -> String {
    // Below one, two decimals would round a tenge in dollars to 0.
    if value > 0.0 && value < 1.0 {
        let text = format!("{value:.4}");
        return text.trim_end_matches('0').to_owned();
    }
    let rounded = (value * 100.0).round() / 100.0;
    let whole = rounded.trunc() as u64;
    let cents = ((rounded - rounded.trunc()) * 100.0).round() as u64;
    let digits = whole.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if cents > 0 {
        out.push_str(&format!(".{cents:02}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_bank_feed() {
        let xml = "<rates><date>06.12.2026</date>\
            <item><fullname>ДОЛЛАР США</fullname><title>USD</title><description>512.34</description><quant>1</quant></item>\
            <item><title>CNY</title><description>70.5</description><quant>1</quant></item>\
            <item><title>JPY</title><description>339.1</description><quant>100</quant></item></rates>";
        let rates = parse(xml);
        assert_eq!(rates["USD"], 512.34);
        assert_eq!(rates["CNY"], 70.5);
        assert!((rates["JPY"] - 3.391).abs() < 1e-9);
    }

    #[test]
    fn rates_between_any_two_currencies_go_through_the_tenge() {
        let rates = Rates { date: String::new(), kzt: [("USD".to_owned(), 500.0), ("EUR".to_owned(), 550.0)].into() };
        assert_eq!(rates.rate("USD", "KZT"), Some(500.0));
        assert_eq!(rates.rate("KZT", "USD"), Some(0.002));
        assert_eq!(rates.rate("EUR", "USD"), Some(1.1));
        assert_eq!(rates.rate("USD", "NZD"), None);
        assert_eq!(money("USD", "100"), "$100 USD");
        assert_eq!(money("KZT", "100"), "100 ₸");
        assert_eq!(money("PLN", "100"), "100 PLN");
    }

    #[test]
    fn amounts() {
        assert_eq!(amount("$123"), Some(123.0));
        assert_eq!(amount("$ 1 250,5"), Some(1250.5));
        assert_eq!(amount("$ls"), None);
        assert_eq!(amount("$"), None);
        assert_eq!(amount("123"), None);
    }

    #[test]
    fn formatting() {
        assert_eq!(format(1234567.891), "1\u{202f}234\u{202f}567.89");
        assert_eq!(format(63017.0), "63\u{202f}017");
        assert_eq!(format(0.24), "0.24");
        assert_eq!(format(0.001953), "0.002");
        assert_eq!(format(1.5), "1.50");
        assert_eq!(format(999.999), "1\u{202f}000");
    }
}
