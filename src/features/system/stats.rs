//! Readings from /proc and /sys. Each function reads a few small files; the
//! callers decide how often.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::OnceLock;

/// Jiffies from the aggregate `cpu` line of /proc/stat: (busy, total).
/// Reads only the first line instead of the entire file (which carries thousands
/// of bytes of per-IRQ counters).
pub fn cpu_times() -> Option<(u64, u64)> {
    let file = fs::File::open("/proc/stat").ok()?;
    let mut line = String::with_capacity(128);
    BufReader::new(file).read_line(&mut line).ok()?;
    parse_cpu(&line)
}

fn parse_cpu(line: &str) -> Option<(u64, u64)> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let mut total = 0u64;
    let mut idle = 0u64;
    let mut count = 0usize;
    for field in fields.take(8) {
        let v: u64 = field.parse().ok()?;
        total += v;
        if count == 3 || count == 4 {
            idle += v;
        }
        count += 1;
    }
    (count >= 5).then_some((total - idle, total))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    /// KiB.
    pub total: u64,
    pub used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

pub fn memory() -> Option<Memory> {
    parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_meminfo(text: &str) -> Option<Memory> {
    let (mut total, mut available, mut swap_total, mut swap_free) = (None, None, None, None);
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else { continue };
        let val = || rest.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
        match key {
            "MemTotal" => total = Some(val()),
            "MemAvailable" => available = Some(val()),
            "SwapTotal" => swap_total = Some(val()),
            "SwapFree" => swap_free = Some(val()),
            _ => continue,
        }
        if total.is_some() && available.is_some() && swap_total.is_some() && swap_free.is_some() {
            break;
        }
    }
    let total = total?;
    let available = available?;
    let swap_total = swap_total.unwrap_or(0);
    let swap_free = swap_free.unwrap_or(0);
    Some(Memory {
        total,
        used: total.saturating_sub(available),
        swap_total,
        swap_used: swap_total.saturating_sub(swap_free),
    })
}

/// "5.1G", "830M" from KiB.
pub fn size(kib: u64) -> String {
    let mib = kib as f64 / 1024.0;
    if mib >= 1000.0 {
        format!("{:.1}G", mib / 1024.0)
    } else {
        format!("{mib:.0}M")
    }
}

/// "1.2 MB/s" from bytes per second.
pub fn rate(bps: f64) -> String {
    match bps {
        b if b >= 1e6 => format!("{:.1} MB/s", b / 1e6),
        b if b >= 1e3 => format!("{:.0} KB/s", b / 1e3),
        b => format!("{b:.0} B/s"),
    }
}

pub fn uptime_secs() -> Option<u64> {
    let text = fs::read_to_string("/proc/uptime").ok()?;
    text.split('.').next()?.parse().ok()
}

pub fn loadavg() -> String {
    fs::read_to_string("/proc/loadavg")
        .map(|t| t.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

pub fn kernel() -> String {
    static KERNEL: OnceLock<String> = OnceLock::new();
    KERNEL
        .get_or_init(|| {
            fs::read_to_string("/proc/sys/kernel/osrelease").map(|t| t.trim().to_owned()).unwrap_or_default()
        })
        .clone()
}

pub fn hostname() -> String {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        fs::read_to_string("/proc/sys/kernel/hostname").map(|t| t.trim().to_owned()).unwrap_or_default()
    })
    .clone()
}

/// Average current CPU frequency in MHz, from cpufreq.
pub fn cpu_mhz() -> Option<u64> {
    let mut sum = 0;
    let mut n = 0;
    for entry in fs::read_dir("/sys/devices/system/cpu/cpufreq").ok()?.flatten() {
        if let Some(khz) = read_u64(&entry.path().join("scaling_cur_freq")) {
            sum += khz;
            n += 1;
        }
    }
    (n > 0).then(|| sum / n / 1000)
}

/// One reading per hwmon chip that matters: (label, °C).
pub fn temperatures() -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/hwmon") else { return out };
    let mut chips: Vec<_> = dir.flatten().map(|e| e.path()).collect();
    chips.sort();
    for chip in chips {
        let name = fs::read_to_string(chip.join("name")).unwrap_or_default().trim().to_owned();
        let label = match name.as_str() {
            "coretemp" | "k10temp" | "zenpower" => "CPU",
            "nvme" => "NVMe",
            "acpitz" => "ACPI",
            "iwlwifi_1" | "iwlwifi" => "Wi-Fi",
            "amdgpu" | "nouveau" => "GPU",
            "pch_cannonlake" | "pch_tigerlake" | "pch_alderlake" => "PCH",
            "nct6775" | "it87" | "asus-ec-sensors" | "thinkpad" | "dell_smm" => "Board",
            "BAT0" | "BAT1" => "Battery",
            _ => continue,
        };
        // temp1 is the package / composite sensor on every chip listed above.
        if let Some(milli) = read_u64(&chip.join("temp1_input")) {
            out.push((label.to_owned(), milli as f64 / 1000.0));
        }
    }
    out
}

/// Where the GPU's load is read. amdgpu says it in sysfs. NVIDIA's driver says it
/// only through `nvidia-smi`, which is kept running here and writes a line every
/// two seconds (starting it anew each time costs ~40 ms of CPU). Intel has no
/// figure a user may read, so there is none.
pub enum Gpu {
    Sysfs(std::path::PathBuf),
    /// The last line of `nvidia-smi`, percent; negative before the first and
    /// after it has gone.
    Smi(std::sync::Arc<std::sync::atomic::AtomicI32>),
    None,
}

impl Gpu {
    pub fn find() -> Gpu {
        use std::sync::atomic::{AtomicI32, Ordering};
        let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten().filter_map(Result::ok);
        for card in cards.filter(|c| c.file_name().to_string_lossy().starts_with("card")) {
            let busy = card.path().join("device/gpu_busy_percent");
            if busy.is_file() {
                return Gpu::Sysfs(busy);
            }
        }
        if gtk::glib::find_program_in_path("nvidia-smi").is_none() {
            return Gpu::None;
        }
        let child = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits", "-l", "2"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return Gpu::None };
        let Some(out) = child.stdout.take() else { return Gpu::None };
        let load = std::sync::Arc::new(AtomicI32::new(-1));
        let seen = load.clone();
        // It ends with the shell: its next line after that has nowhere to go.
        let reader = std::thread::Builder::new().name("yamato-gpu".into()).spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                // Several cards write a line each; the last one read stands.
                seen.store(line.trim().parse().unwrap_or(-1), Ordering::Relaxed);
            }
            seen.store(-1, Ordering::Relaxed);
            let _ = child.wait();
        });
        if reader.is_err() {
            return Gpu::None;
        }
        Gpu::Smi(load)
    }

    /// Percent of the GPU in use, when something says it.
    pub fn load(&self) -> Option<f64> {
        match self {
            Gpu::Sysfs(path) => std::fs::read_to_string(path).ok()?.trim().parse().ok(),
            Gpu::Smi(load) => {
                let percent = load.load(std::sync::atomic::Ordering::Relaxed);
                (percent >= 0).then(|| f64::from(percent))
            }
            Gpu::None => None,
        }
    }
}

/// NVIDIA proprietary GPU temperature via `nvidia-smi` (call only on a worker thread).
pub fn nvidia_temp() -> Option<f64> {
    static HAS_SMI: OnceLock<bool> = OnceLock::new();
    if !*HAS_SMI.get_or_init(|| gtk::glib::find_program_in_path("nvidia-smi").is_some()) {
        return None;
    }
    let out = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=temperature.gpu", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse::<f64>().ok()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatteryHealth {
    pub health: Option<f64>,
    pub cycles: Option<u64>,
    pub design_wh: Option<f64>,
    pub full_wh: Option<f64>,
}

pub fn battery_health() -> Option<BatteryHealth> {
    let dir = fs::read_dir("/sys/class/power_supply")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| fs::read_to_string(p.join("type")).is_ok_and(|t| t.trim() == "Battery"))?;
    // energy_* in µWh, or charge_* in µAh on some batteries (then no Wh figures).
    let (full, design) = match (read_u64(&dir.join("energy_full")), read_u64(&dir.join("energy_full_design"))) {
        (Some(f), Some(d)) => (Some(f as f64 / 1e6), Some(d as f64 / 1e6)),
        _ => (None, None),
    };
    let health = match (full, design) {
        (Some(f), Some(d)) if d > 0.0 => Some(f / d * 100.0),
        _ => match (read_u64(&dir.join("charge_full")), read_u64(&dir.join("charge_full_design"))) {
            (Some(f), Some(d)) if d > 0 => Some(f as f64 / d as f64 * 100.0),
            _ => None,
        },
    };
    let cycles = read_u64(&dir.join("cycle_count")).filter(|&c| c > 0);
    Some(BatteryHealth { health, cycles, design_wh: design, full_wh: full })
}

/// (mount point, used bytes, size bytes) for real filesystems, one line per device.
pub fn disks() -> Vec<(String, u64, u64)> {
    use gtk::{gio, prelude::*};
    let Ok(mounts) = fs::read_to_string("/proc/self/mounts") else { return Vec::new() };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for line in mounts.lines() {
        let mut f = line.split_whitespace();
        let (Some(dev), Some(point), Some(kind)) = (f.next(), f.next(), f.next()) else { continue };
        if !dev.starts_with("/dev/") || !matches!(kind, "btrfs" | "ext4" | "xfs" | "f2fs" | "vfat" | "exfat" | "ntfs3")
        {
            continue;
        }
        // btrfs subvolumes share the device: count it once, under its first mount.
        if seen.contains(&dev) || point.starts_with("/boot") && kind != "vfat" {
            continue;
        }
        seen.push(dev);
        let point = point.replace("\\040", " ");
        let info = gio::File::for_path(&point).query_filesystem_info(
            "filesystem::size,filesystem::free",
            gio::Cancellable::NONE,
        );
        if let Ok(info) = info {
            let size = info.attribute_uint64("filesystem::size");
            let free = info.attribute_uint64("filesystem::free");
            if size > 0 {
                out.push((point, size.saturating_sub(free), size));
            }
        }
    }
    out
}

/// Received and sent bytes over every interface but loopback and tunnels.
pub fn net_bytes() -> (u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/net/dev") else { return (0, 0) };
    parse_net_dev(&text)
}

fn parse_net_dev(text: &str) -> (u64, u64) {
    let mut rx = 0;
    let mut tx = 0;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else { continue };
        let iface = iface.trim();
        // Tunnel and container bridge traffic is already counted on the physical link.
        if iface == "lo"
            || iface.starts_with("wg")
            || iface.starts_with("tun")
            || iface.starts_with("CloudflareWARP")
            || iface.starts_with("docker")
            || iface.starts_with("br-")
            || iface.starts_with("veth")
            || iface.starts_with("virbr")
            || iface.starts_with("tailscale")
        {
            continue;
        }
        let mut nums = rest.split_whitespace().filter_map(|n| n.parse::<u64>().ok());
        if let (Some(r), Some(t)) = (nums.next(), nums.nth(7)) {
            rx += r;
            tx += t;
        }
    }
    (rx, tx)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    /// utime + stime, jiffies.
    pub ticks: u64,
    /// Resident set, KiB.
    pub rss: u64,
}

/// Every process with its CPU ticks and resident memory.
pub fn processes() -> Vec<Proc> {
    let page_kib = 4;
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else { return out };
    for entry in dir.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        if let Some(mut p) = parse_stat(pid, &stat) {
            p.rss *= page_kib;
            out.push(p);
        }
    }
    out
}

fn parse_stat(pid: u32, stat: &str) -> Option<Proc> {
    // The name is in parentheses and may itself contain spaces and parentheses.
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat.get(open + 1..close)?.to_owned();
    let mut fields = stat.get(close + 2..)?.split_whitespace();
    // After the name: state(0) … utime(11) stime(12) … rss(21), in pages.
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    let rss: u64 = fields.nth(8)?.parse().ok()?;
    Some(Proc { pid, name, ticks: utime + stime, rss })
}

fn read_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_line() {
        assert_eq!(parse_cpu("cpu  100 0 50 800 50 0 0 0 0 0"), Some((150, 1000)));
        assert_eq!(parse_cpu("cpu0 1 2 3 4 5"), None);
    }

    #[test]
    fn meminfo() {
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 10 kB\nMemAvailable: 400 kB\nSwapTotal: 200 kB\nSwapFree: 150 kB\n");
        assert_eq!(m, Some(Memory { total: 1000, used: 600, swap_total: 200, swap_used: 50 }));
    }

    #[test]
    fn sizes() {
        assert_eq!(size(512 * 1024), "512M");
        assert_eq!(size(5 * 1024 * 1024 + 100 * 1024), "5.1G");
        assert_eq!(rate(1_500_000.0), "1.5 MB/s");
    }

    #[test]
    fn stat_with_odd_name() {
        let line = "42 (Web (Content)) S 1 42 42 0 -1 4194560 0 0 0 0 30 12 0 0 20 0 9 0 100 2000000 512 18446744073709551615";
        let p = parse_stat(42, line).unwrap();
        assert_eq!((p.name.as_str(), p.ticks, p.rss), ("Web (Content)", 42, 512));
        // Truncated /proc/pid/stat must never panic.
        assert_eq!(parse_stat(1, "1 (x)"), None);
        assert_eq!(parse_stat(1, "1 (x) "), None);
    }

    #[test]
    fn net_dev_skips_loopback_and_tunnels() {
        let text = "h1\nh2\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  wlan0: 2000 9 0 0 0 0 0 0 300 4 0 0 0 0 0 0\n   wg0: 50 1 0 0 0 0 0 0 50 1 0 0 0 0 0 0\n docker0: 999 0 0 0 0 0 0 0 888 0 0 0 0 0 0 0\n  vethab12: 777 0 0 0 0 0 0 0 666 0 0 0 0 0 0 0\n tailscale0: 111 0 0 0 0 0 0 0 222 0 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(text), (2000, 300));
    }
}
