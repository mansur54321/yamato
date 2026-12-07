//! `yamato msg …`: one JSON line per request on a unix socket in XDG_RUNTIME_DIR.
//! Request: a JSON array of strings. Reply: `{"ok": bool, "msg": "…"}`.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::time::Duration;

use gtk::{glib, prelude::*};

use crate::app::Shell;
use crate::msg::{Reply, socket_path};

type Job = (Vec<String>, mpsc::Sender<Reply>);

pub fn serve(shell: &Shell) -> Result<(), String> {
    let runner = shell.clone();
    serve_at(socket_path()?, shell.app(), move |args| runner.run_command(args))
}

/// Answers requests on the socket at `path` with `run`, on the main loop, until
/// `app` shuts down.
pub fn serve_at(
    path: std::path::PathBuf,
    app: &gtk::Application,
    run: impl Fn(&[String]) -> Result<String, String> + 'static,
) -> Result<(), String> {
    if UnixStream::connect(&path).is_ok() {
        return Err(format!("yamato is already running ({})", path.display()));
    }
    let _ = std::fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).map_err(|e| format!("ipc: bind {}: {e}", path.display()))?;
    let (tx, rx) = async_channel::unbounded::<Job>();
    std::thread::Builder::new()
        .name("yamato-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        if let Err(e) = handle(&stream, &tx) {
                            log::debug!("ipc: {e}");
                        }
                    }
                    Err(e) => log::warn!("ipc: accept: {e}"),
                }
                if tx.is_closed() {
                    break;
                }
            }
        })
        .map_err(|e| format!("ipc: thread: {e}"))?;

    glib::spawn_future_local(async move {
        while let Ok((args, reply)) = rx.recv().await {
            let reply_value = match run(&args) {
                Ok(msg) => Reply { ok: true, msg },
                Err(msg) => Reply { ok: false, msg },
            };
            let _ = reply.send(reply_value);
        }
    });
    app.connect_shutdown(move |_| {
        let _ = std::fs::remove_file(&path);
    });
    Ok(())
}

fn handle(stream: &UnixStream, tx: &async_channel::Sender<Job>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Vec<String>>(&line) {
        Ok(args) => {
            let (reply_tx, reply_rx) = mpsc::channel();
            if tx.send_blocking((args, reply_tx)).is_err() {
                return Ok(());
            }
            reply_rx.recv_timeout(Duration::from_secs(10)).unwrap_or(Reply {
                ok: false,
                msg: "the shell did not answer in time".into(),
            })
        }
        Err(e) => Reply { ok: false, msg: format!("bad request: {e}") },
    };
    let mut out = serde_json::to_string(&reply)?;
    out.push('\n');
    let mut stream = stream;
    stream.write_all(out.as_bytes())
}
