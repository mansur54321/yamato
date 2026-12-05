//! `yamato google-login`: Google's sign-in for installed apps (a loopback redirect
//! with PKCE) with the Calendar read and event scopes. The OAuth client comes from
//! `google-client.json` in the config dir (the JSON Google Cloud Console gives for a
//! desktop client); the token is saved for the agenda, which is then refreshed.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use chrono::Utc;
use gtk::glib;
use serde::Deserialize;

use super::google::{self, Credentials};
use super::net;
use crate::util;

const AUTH_URI: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const SCOPES: &str = "https://www.googleapis.com/auth/calendar.readonly https://www.googleapis.com/auth/calendar.events";
const WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Deserialize)]
struct ClientFile {
    installed: Client,
}

#[derive(Deserialize)]
struct Client {
    client_id: String,
    client_secret: String,
    token_uri: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
}

pub fn run() -> ExitCode {
    match login() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yamato google-login: {e}");
            ExitCode::FAILURE
        }
    }
}

fn login() -> Result<(), String> {
    let client_path = util::config_dir().join("google-client.json");
    let client = std::fs::read(&client_path)
        .ok()
        .and_then(|text| serde_json::from_slice::<ClientFile>(&text).ok())
        .ok_or_else(|| format!("no desktop OAuth client in {}", client_path.display()))?
        .installed;

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("listening: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = base64url(&random(32)?);
    let state = base64url(&random(16)?);
    let query = [
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("response_type", "code"),
        ("scope", SCOPES),
        ("code_challenge", &challenge(&verifier)),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ];
    let pairs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", net::encode_segment(v))).collect();
    let url = format!("{AUTH_URI}?{}", pairs.join("&"));
    eprintln!("Sign in in the browser. If it did not open, visit:\n{url}");
    let _ = Command::new("xdg-open").arg(&url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();

    std::thread::spawn(|| {
        std::thread::sleep(WAIT);
        eprintln!("yamato google-login: no answer from the browser, giving up");
        std::process::exit(1);
    });
    let params = loop {
        let (stream, _) = listener.accept().map_err(|e| format!("waiting for the browser: {e}"))?;
        if let Some(params) = answer(stream) {
            break params;
        }
    };
    let param = |key: &str| params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if param("state") != Some(state.as_str()) {
        return Err("the browser's answer does not match this sign-in".into());
    }
    if let Some(error) = param("error") {
        return Err(format!("Google refused: {error}"));
    }
    let code = param("code").ok_or("no authorization code")?;

    let token_uri = client.token_uri.clone().unwrap_or_else(|| TOKEN_URI.into());
    let tokens: Tokens = net::agent()
        .post(&token_uri)
        .send_form([
            ("code", code),
            ("client_id", client.client_id.as_str()),
            ("client_secret", client.client_secret.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", verifier.as_str()),
        ])
        .and_then(|mut r| r.body_mut().read_json())
        .map_err(|e| format!("token exchange: {}", net::describe(&e)))?;
    let refresh_token = tokens.refresh_token.ok_or("Google sent no refresh token")?;
    let expiry = Utc::now() + chrono::Duration::seconds(tokens.expires_in.unwrap_or(3600));
    let creds = Credentials {
        token: Some(tokens.access_token),
        expiry: Some(expiry.to_rfc3339()),
        refresh_token,
        token_uri: Some(token_uri),
        client_id: client.client_id,
        client_secret: client.client_secret,
    };
    let path = google::token_path();
    let json = serde_json::to_vec_pretty(&creds).map_err(|e| e.to_string())?;
    util::write_atomic(&path, &json).map_err(|e| format!("saving {}: {e}", path.display()))?;
    eprintln!("Signed in, token saved to {}", path.display());
    // Tell a running shell; it may well not be running.
    let _ = crate::msg::client(&["agenda".into(), "refresh".into()]);
    Ok(())
}

/// Reads one HTTP request; the redirect's query, or `None` for anything else (a
/// favicon), which gets a 404.
fn answer(mut stream: TcpStream) -> Option<Vec<(String, String)>> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    BufReader::new((&stream).take(8192)).read_line(&mut line).ok()?;
    let params = line
        .split_whitespace()
        .nth(1)
        .and_then(|target| target.split_once('?'))
        .map(|(_, query)| parse_query(query))
        .filter(|p| p.iter().any(|(k, _)| k == "state"));
    let (status, body) = match params {
        Some(_) => ("200 OK", "<!doctype html><meta charset=utf-8><title>yamato</title><p>Done, you can close this tab."),
        None => ("404 Not Found", ""),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    params
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(k)?, decode(v)?))
        })
        .collect()
}

/// Percent-decoding of a query component (`+` is a space).
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
            }
            b => out.push(b),
        }
    }
    String::from_utf8(out).ok()
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(bytes)
}

fn base64url(bytes: &[u8]) -> String {
    glib::base64_encode(bytes).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// PKCE's S256 code challenge.
fn challenge(verifier: &str) -> String {
    let mut sha = glib::Checksum::new(glib::ChecksumType::Sha256).expect("SHA-256");
    sha.update(verifier.as_bytes());
    base64url(&sha.digest())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn redirect_query() {
        let params = parse_query("state=a%2Fb&code=4%2F0Ab+c&scope=x");
        assert_eq!(params[0], ("state".into(), "a/b".into()));
        assert_eq!(params[1], ("code".into(), "4/0Ab c".into()));
        assert_eq!(decode("%zz"), None);
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }
}
