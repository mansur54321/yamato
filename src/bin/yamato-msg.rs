//! `yamato-msg <cmd> [args…]` is `yamato msg <cmd> [args…]` for hotkeys and scripts:
//! it links no GTK, so it starts in about a millisecond.

#[path = "../msg.rs"]
mod msg;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    msg::client(&args)
}
