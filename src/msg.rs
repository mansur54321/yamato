//! The client half of `yamato msg` (the shell's half is ipc.rs). Only std and serde:
//! src/bin/yamato-msg.rs includes this file, so a hotkey does not pay the ~50 ms the
//! full binary spends loading GTK and the GL driver before `main()`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub msg: String,
}

/// `$XDG_RUNTIME_DIR/yamato-<wayland display>.sock`, so a nested session gets its own.
pub fn socket_path() -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display = Path::new(&display)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("bad WAYLAND_DISPLAY")?;
    Ok(PathBuf::from(runtime).join(format!("yamato-{display}.sock")))
}

pub fn client(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: yamato msg <command> [args…]   (`yamato msg help` lists commands)");
        return ExitCode::from(2);
    }
    match request(args) {
        Ok(Reply { ok: true, msg }) => {
            if !msg.is_empty() {
                println!("{msg}");
            }
            ExitCode::SUCCESS
        }
        Ok(Reply { ok: false, msg }) => {
            eprintln!("yamato: {msg}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("yamato: {e}");
            ExitCode::FAILURE
        }
    }
}

fn request(args: &[String]) -> Result<Reply, String> {
    request_at(&socket_path()?, args, Duration::from_secs(15))
}

/// One request to the socket at `path`, waiting `timeout` for the reply.
pub fn request_at(path: &Path, args: &[String], timeout: Duration) -> Result<Reply, String> {
    let mut stream = UnixStream::connect(path)
        .map_err(|e| format!("cannot reach the shell at {}: {e}", path.display()))?;
    stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let mut line = serde_json::to_string(args).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(&stream).read_line(&mut reply).map_err(|e| e.to_string())?;
    serde_json::from_str(&reply).map_err(|e| format!("bad reply: {e}"))
}
