use std::cell::RefCell;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gtk::{glib, prelude::*};

/// Tune glibc malloc before threads or GTK start:
/// - cap arenas to 2 so transient worker threads never hold 64 MB per-thread arenas;
/// - lower mmap/trim thresholds to 128 KiB so large transient image/decode buffers
///   are `munmap`ped straight back to the kernel instead of permanently bloating `[heap]`.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_MMAP_THRESHOLD: i32 = -3;
        const M_ARENA_MAX: i32 = -8;
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        // SAFETY: called once during single-threaded startup before allocations/threads.
        unsafe {
            mallopt(M_ARENA_MAX, 1);
            mallopt(M_MMAP_THRESHOLD, 128 * 1024);
            mallopt(M_TRIM_THRESHOLD, 128 * 1024);
        }
    }
}

/// Return free top-of-heap pages back to the OS after heavy transient allocations
/// (startup, image decoding, panel/overlay unrealize).
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc `malloc_trim(0)` is thread-safe and idempotent.
        unsafe {
            malloc_trim(0);
        }
    }
}

/// Shared HTTP client (one TLS root store & connection pool across agenda, weather, art).
pub fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into()
    })
}

pub fn config_dir() -> PathBuf {
    glib::user_config_dir().join("yamato")
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join("yamato")
}

pub fn cache_dir() -> PathBuf {
    glib::user_cache_dir().join("yamato")
}

/// True inside the nested test compositor (`YAMATO_TEST=1`). Features must not take
/// over host-session D-Bus names (notifications, tray watcher) in this mode.
pub fn is_test() -> bool {
    std::env::var_os("YAMATO_TEST").is_some_and(|v| v == "1")
}

/// Whether this instance may own session-wide D-Bus names (the notification server,
/// the tray watcher): always in a real session; in tests only on the private bus
/// that `scripts/nested.sh` starts for `YAMATO_PRIVATE_BUS=1`.
pub fn may_own_bus_names() -> bool {
    !is_test() || std::env::var_os("YAMATO_PRIVATE_BUS").is_some_and(|v| v == "1")
}

/// Restarts the systemd user unit yamato runs in: yamato.service under niri,
/// yamato-hyprland.service under Hyprland. False when it runs outside a unit.
pub fn restart_self() -> bool {
    let Some(unit) = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|c| own_unit(&c)) else {
        return false;
    };
    spawn_argv(&["systemctl", "--user", "--no-block", "restart", &unit]);
    true
}

/// The unit in a cgroup v2 line: "0::/user.slice/…/session.slice/yamato-hyprland.service".
fn own_unit(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let unit = path.rsplit('/').next()?;
    (unit.starts_with("yamato") && unit.ends_with(".service")).then(|| unit.to_owned())
}

/// Runs a shell command line detached from yamato; GLib reaps the child.
pub fn spawn(cmdline: &str) {
    spawn_argv(&["sh", "-c", cmdline]);
}

/// Detached from yamato in its own transient scope: a restart of yamato.service
/// kills the whole cgroup, and the programs started from the shell must outlive it.
pub fn spawn_argv(argv: &[&str]) {
    let Some((prog, args)) = argv.split_first() else {
        return;
    };
    let scoped = spawn_child(
        "systemd-run",
        ["--user", "--scope", "--collect", "--quiet", "--slice=app.slice", "--", prog]
            .into_iter()
            .chain(args.iter().copied()),
    );
    // No systemd-run (or no user manager): start it plainly, in yamato's cgroup.
    if scoped.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && let Err(e) = spawn_child(prog, args.iter().copied())
    {
        log::warn!("spawn {prog}: {e}");
    }
}

/// Opens a URI in the default handler inside its own app.slice scope (never in
/// yamato's cgroup). Skipped in test mode so tests never spawn host browsers.
pub fn open_uri(uri: &str) {
    if is_test() {
        log::info!("test mode: would open {uri}");
        return;
    }
    spawn_argv(&["xdg-open", uri]);
}

/// Finds the `.desktop` file on disk for an `AppInfo` id (e.g. `kitty.desktop`).
fn desktop_file_path(id: &str) -> Option<PathBuf> {
    std::iter::once(glib::user_data_dir())
        .chain(glib::system_data_dirs())
        .map(|d| d.join("applications").join(id))
        .find(|p| p.is_file())
}

/// Launches a `.desktop` application inside its own `app.slice` scope via `gio launch`
/// so restarting yamato never kills user apps. Falls back to its commandline or
/// `info.launch` if the desktop file or `gio` binary is unavailable.
pub fn launch_app_info(info: &gtk::gio::AppInfo) {
    if is_test() {
        log::info!("test mode: would launch {}", info.name());
        return;
    }
    if let Some(id) = info.id()
        && let Some(path) = desktop_file_path(&id)
        && glib::find_program_in_path("gio").is_some()
    {
        spawn_argv(&["gio", "launch", &path.to_string_lossy()]);
        return;
    }
    if let Some(cmd) = info.commandline() {
        let stripped = cmd
            .to_string_lossy()
            .split_whitespace()
            .filter(|w| !(w.len() == 2 && w.starts_with('%')))
            .collect::<Vec<_>>()
            .join(" ");
        if !stripped.is_empty() {
            spawn(&stripped);
            return;
        }
    }
    let ctx = gtk::gdk::Display::default().map(|d| d.app_launch_context());
    if let Err(e) = info.launch(&[], ctx.as_ref()) {
        log::warn!("launch {}: {e}", info.name());
    }
}

/// Gives a clickable widget the standard pointer cursor.
pub fn set_pointer(widget: &impl IsA<gtk::Widget>) {
    widget.set_cursor_from_name(Some("pointer"));
}

fn spawn_child<'a>(prog: &str, args: impl IntoIterator<Item = &'a str>) -> std::io::Result<()> {
    let child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    glib::child_watch_add_local(glib::Pid(child.id() as i32), |_, _| {});
    Ok(())
}

/// Atomically replaces `path` with `contents` (write to a temp file, then rename),
/// skipping the write when the content is already identical. New files are readable
/// by the user only: some hold personal data (task and calendar caches).
pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if std::fs::read(path).is_ok_and(|old| old == contents) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // A temp name per call: worker threads, or a second instance sharing the cache,
    // may write the same path at once.
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("yamato-tmp.{}.{seq}", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let written = file.write_all(contents);
    drop(file);
    written.and_then(|()| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

const KANJI_DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];

/// Japanese numeral for 0..=99 (一, 十, 十一, 二十 …); larger numbers stay Arabic.
pub fn kanji_number(n: u32) -> String {
    match n {
        0..=9 => KANJI_DIGITS[n as usize].to_owned(),
        10..=99 => {
            let (tens, ones) = (n / 10, n % 10);
            let mut s = String::new();
            if tens > 1 {
                s.push_str(KANJI_DIGITS[tens as usize]);
            }
            s.push('十');
            if ones > 0 {
                s.push_str(KANJI_DIGITS[ones as usize]);
            }
            s
        }
        _ => n.to_string(),
    }
}

pub fn kanji_weekday(day: chrono::Weekday) -> &'static str {
    use chrono::Weekday::*;
    match day {
        Mon => "月",
        Tue => "火",
        Wed => "水",
        Thu => "木",
        Fri => "金",
        Sat => "土",
        Sun => "日",
    }
}

/// Runs `f` on a primary-button press, in the capture phase. Bar modules open their
/// panels this way rather than on `clicked`: the press already takes keyboard focus
/// from the open panel, which closes it, and the release would open it again.
pub fn on_press(widget: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let click = gtk::GestureClick::builder()
        .button(gtk::gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    click.connect_pressed(move |_, _, _, _| f());
    widget.add_controller(click);
}

/// Busy feedback follows the same animation preference as the panels.
pub fn spinner() -> gtk::Box {
    // GtkSpinner fades in too late for short operations. This ring is visible
    // even with motion disabled and only rotates while its panel is mapped.
    let indicator = gtk::Box::builder().halign(gtk::Align::Center).valign(gtk::Align::Center)
        .css_classes(["yamato-busy"]).can_target(false).build();
    let weak = indicator.downgrade();
    crate::anim::watch_enabled(&indicator, move |enabled| {
        if let Some(w) = weak.upgrade() {
            crate::features::power::set_class(&w, "moving", enabled && w.is_mapped());
        }
    });
    indicator.connect_map(|w| crate::features::power::set_class(w, "moving", crate::anim::motion().enabled));
    indicator.connect_unmap(|w| w.remove_css_class("moving"));
    indicator
}

/// A Material Symbols glyph by ligature name ("volume_up"), as quickshell ii draws
/// its icons. `.icon` sets the font; `.fill` switches the FILL axis on.
pub fn icon(name: &str) -> gtk::Label {
    gtk::Label::builder().label(name).css_classes(["icon"]).build()
}

/// Hidden bar slot used until a feature provides its real widget.
pub fn placeholder(name: &str) -> gtk::Widget {
    gtk::Box::builder()
        .css_classes(["module", name])
        .visible(false)
        .build()
        .upcast()
}

type Callback<T> = Rc<dyn Fn(&T) -> glib::ControlFlow>;

/// A list of change listeners. A listener returning `ControlFlow::Break` is dropped,
/// which is how widgets unsubscribe once they are gone (hold them through weak refs).
pub struct Subscribers<T: ?Sized> {
    list: RefCell<Vec<Callback<T>>>,
}

impl<T: ?Sized> Default for Subscribers<T> {
    fn default() -> Self {
        Self { list: RefCell::new(Vec::new()) }
    }
}

impl<T: ?Sized> Subscribers<T> {
    pub fn add(&self, f: impl Fn(&T) -> glib::ControlFlow + 'static) {
        self.list.borrow_mut().push(Rc::new(f));
    }

    pub fn emit(&self, value: &T) {
        let len = self.list.borrow().len();
        if len == 0 {
            return;
        }
        let snapshot: Vec<_> = self.list.borrow().clone();
        let mut dead: Vec<*const ()> = Vec::new();
        for f in &snapshot {
            if f(value).is_break() {
                dead.push(Rc::as_ptr(f) as *const ());
            }
        }
        if !dead.is_empty() {
            self.list
                .borrow_mut()
                .retain(|f| !dead.contains(&(Rc::as_ptr(f) as *const ())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_unit_from_cgroup() {
        let line = "0::/user.slice/user-1000.slice/user@1000.service/session.slice/yamato-hyprland.service\n";
        assert_eq!(own_unit(line).as_deref(), Some("yamato-hyprland.service"));
        assert_eq!(own_unit("0::/user.slice/user-1000.slice/session-2.scope\n"), None);
    }

    #[test]
    fn kanji_numbers() {
        let got: Vec<_> = [1, 2, 9, 10, 11, 20, 21, 99, 100]
            .into_iter()
            .map(kanji_number)
            .collect();
        assert_eq!(got, ["一", "二", "九", "十", "十一", "二十", "二十一", "九十九", "100"]);
    }

    #[test]
    fn concurrent_writes_leave_one_whole_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("yamato-write-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cache.json");
        let payloads: Vec<Vec<u8>> = (0..8).map(|i| vec![b'a' + i; 256 * 1024]).collect();
        let start = std::sync::Barrier::new(payloads.len());
        std::thread::scope(|s| {
            for payload in &payloads {
                let (start, path) = (&start, &path);
                s.spawn(move || {
                    start.wait();
                    write_atomic(path, payload).unwrap();
                });
            }
        });
        assert!(payloads.contains(&std::fs::read(&path).unwrap()), "one complete payload");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["cache.json"], "no temp files left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_write_removes_its_temp_file() {
        let dir = std::env::temp_dir().join(format!("yamato-write-atomic-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The rename fails: a directory is in the way.
        let path = dir.join("cache.json");
        std::fs::create_dir_all(&path).unwrap();
        assert!(write_atomic(&path, b"data").is_err());
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["cache.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
