//! yamato — a native shell for niri: a thin bar, spring-animated panels, OSD and
//! instantly switchable styles. GTK4 + layer-shell, everything event-driven.

#[macro_use]
mod i18n;

mod anim;
mod app;
mod bar;
mod config;
mod dbus;
mod focus_grab;
mod features;
mod glass;
mod global_shortcuts;
mod hypr;
mod ipc;
mod msg;
mod niri;
mod osd;
mod panel;
mod style;
mod util;
mod widgets;

use std::process::ExitCode;

const HELP: &str = "\
usage: yamato              start the shell on the current Wayland display
       yamato msg <cmd>…   talk to the running shell (`yamato msg help` lists commands)
       yamato google-login sign in to Google Calendar for the agenda
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => app::run(),
        Some("msg") => msg::client(&args[1..]),
        // The shell starts this one itself (features/scene).
        Some("scene-host") => app::run_scene(args.get(1).map_or("", String::as_str)),
        // For a style's own files: the apple as frames of text (see `frames`).
        Some("scene-frames") => match features::scene::frames(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("yamato: {e}");
                ExitCode::FAILURE
            }
        },
        Some("google-login") => features::agenda::google_login(),
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("yamato {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprint!("yamato: unknown argument `{other}`\n\n{HELP}");
            ExitCode::from(2)
        }
    }
}
