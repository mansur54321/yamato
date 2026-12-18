//! Readings from /proc and /sys. Each function reads a few small files; the
//! callers decide how often.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::fs;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Reads from a persistent `/proc` file at offset 0 into a stack buffer with
/// zero `open`/`close` and zero heap allocation.
fn pread_proc<'a>(slot: &'static OnceLock<Option<fs::File>>, path: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    let file = slot.get_or_init(|| fs::File::open(path).ok()).as_ref()?;
    let mut len = 0;
    while len < buf.len() {
        match file.read_at(&mut buf[len..], len as u64) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    std::str::from_utf8(&buf[..len]).ok()
}

/// The monitor and the left sidebar use the same worker-thread samples.
pub struct FastSample {
    pub up: Option<u64>,
    pub loadavg: String,
    pub cpu_mhz: Option<u64>,
    pub temps: Vec<(String, f64)>,
    pub net_bytes: (u64, u64),
    pub procs: Vec<Proc>,
    pub taken: Instant,
}

pub struct SlowSample {
    pub disks: Vec<(String, u64, u64)>,
    pub battery: Option<BatteryHealth>,
}

impl FastSample {
    pub fn add_gpu_temp(&mut self, temperature: Option<f64>) {
        if let Some(t) = temperature && !self.temps.iter().any(|(n, _)| n == "GPU") {
            self.temps.push(("GPU".into(), t));
        }
    }
}

pub fn fast() -> FastSample {
    FastSample {
        up: uptime_secs(),
        loadavg: loadavg(),
        cpu_mhz: cpu_mhz(),
        temps: temperatures(),
        net_bytes: net_bytes(),
        procs: processes(),
        taken: Instant::now(),
    }
}

pub fn slow() -> SlowSample {
    SlowSample { disks: disks(), battery: battery_health() }
}

/// Jiffies from the aggregate `cpu` line of /proc/stat: (busy, total).
/// Reuses one persistent FD and reads only the first 256 bytes into a stack buffer.
pub fn cpu_times() -> Option<(u64, u64)> {
    static STAT_FD: OnceLock<Option<fs::File>> = OnceLock::new();
    let file = STAT_FD.get_or_init(|| fs::File::open("/proc/stat").ok()).as_ref()?;
    let mut buf = [0u8; 256];
    let n = file.read_at(&mut buf, 0).ok()?;
    let text = std::str::from_utf8(&buf[..n]).ok()?;
    let line = text.lines().next()?;
    parse_cpu(line)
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
    static MEMINFO_FD: OnceLock<Option<fs::File>> = OnceLock::new();
    let mut buf = [0u8; 2048];
    let text = pread_proc(&MEMINFO_FD, "/proc/meminfo", &mut buf)?;
    parse_meminfo(text)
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

/// Average current CPU frequency in MHz, from cpufreq (paths discovered once).
pub fn cpu_mhz() -> Option<u64> {
    static PATHS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let paths = PATHS.get_or_init(|| {
        fs::read_dir("/sys/devices/system/cpu/cpufreq")
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("scaling_cur_freq"))
            .filter(|p| p.is_file())
            .collect()
    });
    let mut sum = 0;
    let mut n = 0;
    for path in paths {
        if let Some(khz) = read_u64(path) {
            sum += khz;
            n += 1;
        }
    }
    (n > 0).then(|| sum / n / 1000)
}

/// One reading per hwmon chip that matters: (label, °C) (sensor paths discovered once).
pub fn temperatures() -> Vec<(String, f64)> {
    static SENSORS: OnceLock<Vec<(&'static str, PathBuf)>> = OnceLock::new();
    let sensors = SENSORS.get_or_init(|| {
        let mut out = Vec::new();
        let Ok(dir) = fs::read_dir("/sys/class/hwmon") else { return out };
        let mut chips: Vec<_> = dir.flatten().map(|e| e.path()).collect();
        chips.sort();
        for chip in chips {
            let name = fs::read_to_string(chip.join("name")).unwrap_or_default();
            let label = match name.trim() {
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
            let input = chip.join("temp1_input");
            if input.is_file() {
                out.push((label, input));
            }
        }
        out
    });
    let mut out = Vec::with_capacity(sensors.len());
    for (label, path) in sensors {
        if let Some(milli) = read_u64(path) {
            out.push(((*label).to_owned(), milli as f64 / 1000.0));
        }
    }
    out
}

#[repr(C)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
struct NvmlMemoryV2 {
    version: c_uint,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

/// Direct in-process NVML via `dlopen("libnvidia-ml.so.1")` — replaces a ~30 MB
/// persistent `nvidia-smi` child process, pipe, and reader thread.
pub struct Nvml {
    _lib: *mut c_void,
    device: *mut c_void,
    pci_status: Option<PathBuf>,
    get_util: unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> c_uint,
    get_temp: unsafe extern "C" fn(*mut c_void, c_uint, *mut c_uint) -> c_uint,
    get_mem_v2: Option<unsafe extern "C" fn(*mut c_void, *mut NvmlMemoryV2) -> c_uint>,
    get_mem: Option<unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> c_uint>,
    shutdown: unsafe extern "C" fn() -> c_uint,
}

// SAFETY: NVML device handles and function pointers are thread-safe per NVIDIA docs,
// and `Gpu::reading` is called from the GTK main thread.
unsafe impl Send for Nvml {}
unsafe impl Sync for Nvml {}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}

fn find_nvidia_pci_runtime_status() -> Option<PathBuf> {
    let mut found = None;
    for entry in fs::read_dir("/sys/bus/pci/devices").ok()?.flatten() {
        let dir = entry.path();
        let vendor = fs::read_to_string(dir.join("vendor")).ok();
        let class = fs::read_to_string(dir.join("class")).ok();
        if vendor.as_deref().map(str::trim) == Some("0x10de")
            && class.as_deref().map(str::trim).is_some_and(|c| c.starts_with("0x0300") || c.starts_with("0x0302"))
        {
            let status = dir.join("power/runtime_status");
            if status.is_file() {
                found = Some(status);
            }
        }
    }
    found
}

impl Nvml {
    fn open() -> Option<Self> {
        const RTLD_LAZY: c_int = 1;
        const RTLD_LOCAL: c_int = 0;
        unsafe extern "C" {
            fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> c_int;
        }
        unsafe {
            let lib = dlopen(c"libnvidia-ml.so.1".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let p = dlsym(lib, $name.as_ptr());
                    if p.is_null() {
                        dlclose(lib);
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            let init: unsafe extern "C" fn() -> c_uint = sym!(c"nvmlInit_v2", _);
            let shutdown: unsafe extern "C" fn() -> c_uint = sym!(c"nvmlShutdown", _);
            let get_count: unsafe extern "C" fn(*mut c_uint) -> c_uint = sym!(c"nvmlDeviceGetCount_v2", _);
            let get_handle: unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_uint =
                sym!(c"nvmlDeviceGetHandleByIndex_v2", _);
            let get_util: unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> c_uint =
                sym!(c"nvmlDeviceGetUtilizationRates", _);
            let get_temp: unsafe extern "C" fn(*mut c_void, c_uint, *mut c_uint) -> c_uint =
                sym!(c"nvmlDeviceGetTemperature", _);
            let p_mem_v2 = dlsym(lib, c"nvmlDeviceGetMemoryInfo_v2".as_ptr());
            let get_mem_v2 = (!p_mem_v2.is_null()).then(|| std::mem::transmute(p_mem_v2));
            let p_mem = dlsym(lib, c"nvmlDeviceGetMemoryInfo".as_ptr());
            let get_mem = (!p_mem.is_null()).then(|| std::mem::transmute(p_mem));

            if init() != 0 {
                dlclose(lib);
                return None;
            }
            let mut count: c_uint = 0;
            if get_count(&mut count) != 0 || count == 0 {
                shutdown();
                dlclose(lib);
                return None;
            }
            let mut device: *mut c_void = std::ptr::null_mut();
            if get_handle(count - 1, &mut device) != 0 || device.is_null() {
                shutdown();
                dlclose(lib);
                return None;
            }
            Some(Self {
                _lib: lib,
                device,
                pci_status: find_nvidia_pci_runtime_status(),
                get_util,
                get_temp,
                get_mem_v2,
                get_mem,
                shutdown,
            })
        }
    }

    fn reading(&self) -> Reading {
        // Keep RTD3 hybrid-laptop dGPUs asleep in D3cold when suspended.
        if let Some(status_path) = &self.pci_status
            && fs::read_to_string(status_path).is_ok_and(|s| s.trim() == "suspended")
        {
            return Reading::default();
        }
        let mut util = NvmlUtilization { gpu: 0, memory: 0 };
        let load = unsafe {
            ((self.get_util)(self.device, &mut util) == 0 && util.gpu <= 100).then(|| f64::from(util.gpu))
        };
        let mut temp: c_uint = 0;
        let temperature = unsafe {
            ((self.get_temp)(self.device, 0, &mut temp) == 0).then(|| f64::from(temp))
        };
        let vram_mib = unsafe {
            if let Some(f) = self.get_mem_v2 {
                let mut m = NvmlMemoryV2 {
                    version: (2 << 24) | (std::mem::size_of::<NvmlMemoryV2>() as c_uint),
                    total: 0,
                    reserved: 0,
                    free: 0,
                    used: 0,
                };
                (f(self.device, &mut m) == 0 && m.total > 0 && m.used <= m.total)
                    .then(|| (m.used / (1024 * 1024), m.total / (1024 * 1024)))
            } else if let Some(f) = self.get_mem {
                let mut m = NvmlMemory { total: 0, free: 0, used: 0 };
                (f(self.device, &mut m) == 0 && m.total > 0 && m.used <= m.total)
                    .then(|| (m.used / (1024 * 1024), m.total / (1024 * 1024)))
            } else {
                None
            }
        };
        Reading { load, temperature, vram_mib }
    }
}

/// Where the GPU's load is read. amdgpu says it in sysfs. NVIDIA uses direct
/// in-process NVML (`libnvidia-ml.so.1`, zero child process) with a fallback
/// to `nvidia-smi -l 2` if NVML cannot be loaded.
pub enum Gpu {
    Sysfs(PathBuf),
    Nvml(Nvml),
    Smi(Arc<Mutex<Reading>>),
    None,
}

/// One line from nvidia-smi. A driver may report one field as N/A.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Reading {
    pub load: Option<f64>,
    pub temperature: Option<f64>,
    pub vram_mib: Option<(u64, u64)>,
}

fn parse_smi(line: &str) -> Option<Reading> {
    let mut values = line.split(',').map(str::trim);
    let (load, temp) = (values.next()?, values.next()?);
    let used = values.next().and_then(|s| s.parse::<u64>().ok());
    let total = values.next().and_then(|s| s.parse::<u64>().ok());
    Some(Reading {
        vram_mib: used.zip(total).filter(|&(used, total)| total > 0 && used <= total),
        load: load.trim().parse().ok().filter(|v| (0.0..=100.0).contains(v)),
        temperature: temp.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
    })
}

impl Gpu {
    pub fn find() -> Gpu {
        let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten().filter_map(Result::ok);
        for card in cards.filter(|c| c.file_name().to_string_lossy().starts_with("card")) {
            let busy = card.path().join("device/gpu_busy_percent");
            if busy.is_file() {
                return Gpu::Sysfs(busy);
            }
        }
        if let Some(nvml) = Nvml::open() {
            return Gpu::Nvml(nvml);
        }
        if gtk::glib::find_program_in_path("nvidia-smi").is_none() {
            return Gpu::None;
        }
        let child = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=utilization.gpu,temperature.gpu,memory.used,memory.total", "--format=csv,noheader,nounits", "-l", "2"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return Gpu::None };
        let Some(out) = child.stdout.take() else { return Gpu::None };
        let load = Arc::new(Mutex::new(Reading::default()));
        let seen = load.clone();
        // It ends with the shell: its next line after that has nowhere to go.
        let reader = std::thread::Builder::new().name("yamato-gpu".into()).spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                // Several cards write a line each; the last one read stands.
                if let Some(reading) = parse_smi(&line) {
                    *seen.lock().unwrap() = reading;
                }
            }
            *seen.lock().unwrap() = Reading::default();
            let _ = child.wait();
        });
        if reader.is_err() {
            return Gpu::None;
        }
        Gpu::Smi(load)
    }

    pub fn reading(&self) -> Reading {
        match self {
            Gpu::Sysfs(path) => Reading {
                load: fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok()),
                temperature: None,
                vram_mib: None,
            },
            Gpu::Nvml(nvml) => nvml.reading(),
            Gpu::Smi(last) => *last.lock().unwrap(),
            Gpu::None => Reading::default(),
        }
    }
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
/// Reuses one persistent FD for `/proc/net/dev` and caches per-interface tunnel checks.
pub fn net_bytes() -> (u64, u64) {
    static NET_FD: OnceLock<Option<fs::File>> = OnceLock::new();
    static TUNNEL_CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let mut buf = [0u8; 8192];
    let Some(text) = pread_proc(&NET_FD, "/proc/net/dev", &mut buf) else {
        return (0, 0);
    };
    let cache = TUNNEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    parse_net_dev(text, |iface| {
        if let Ok(map) = cache.lock()
            && let Some(&cached) = map.get(iface)
        {
            return cached;
        }
        // A WireGuard profile may have any name. Its traffic has already
        // passed through the physical interface.
        let is_tun = fs::read_to_string(format!("/sys/class/net/{iface}/uevent"))
            .is_ok_and(|v| v.lines().any(|s| matches!(s, "DEVTYPE=wireguard" | "DEVTYPE=tun")));
        if let Ok(mut map) = cache.lock() {
            if map.len() > 64 {
                map.clear();
            }
            map.insert(iface.to_owned(), is_tun);
        }
        is_tun
    })
}

fn parse_net_dev(text: &str, tunnel: impl Fn(&str) -> bool) -> (u64, u64) {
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
            || tunnel(iface)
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

/// Linux reports user time in hundredths of a second. A newly seen process
/// needs two samples, and can use more than one logical core.
pub fn process_cpu(ticks: u64, before: Option<u64>, elapsed: f64) -> Option<f64> {
    let delta = ticks.checked_sub(before?)?;
    (elapsed > 0.).then(|| delta as f64 / elapsed)
}

#[test]
fn unknown_baseline_is_not_an_idle_process() {
    assert_eq!(process_cpu(210, None, 2.), None);
    assert_eq!(process_cpu(210, Some(211), 2.), None);
    assert_eq!(process_cpu(210, Some(210), 2.), Some(0.));
    assert_eq!(process_cpu(610, Some(210), 2.), Some(200.));
}

/// Every process with its CPU ticks and resident memory.
pub fn processes() -> Vec<Proc> {
    use std::io::Read;
    let page_kib = 4;
    let mut out = Vec::with_capacity(256);
    let mut buf = String::with_capacity(512);
    let Ok(dir) = fs::read_dir("/proc") else { return out };
    for entry in dir.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        buf.clear();
        let Ok(mut file) = fs::File::open(entry.path().join("stat")) else { continue };
        if file.read_to_string(&mut buf).is_err() {
            continue;
        }
        if let Some(mut p) = parse_stat(pid, &buf) {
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
    fn smi_samples() {
        assert_eq!(parse_smi("46, 62"), Some(Reading { load: Some(46.0), temperature: Some(62.0), vram_mib: None }));
        assert_eq!(parse_smi("46, 62, 2815, 6144").unwrap().vram_mib, Some((2815, 6144)));
        assert_eq!(parse_smi("46, 62, N/A, 6144").unwrap().vram_mib, None);
        assert_eq!(parse_smi("0, [N/A]").unwrap().temperature, None);
        assert_eq!(parse_smi("N/A, 59").unwrap().temperature, Some(59.0));
        assert_eq!(parse_smi("103, NaN"), Some(Reading::default()));
        assert_eq!(parse_smi("driver message"), None);
    }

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
    fn a_custom_tunnel_name_must_not_double_count_the_uplink() {
        let sample = "h1\nh2\n eth0: 3400 1 0 0 0 0 0 0 800 1\n studio: 3100 1 0 0 0 0 0 0 660 1\n";
        assert_eq!(parse_net_dev(sample, |name| name == "studio"), (3400, 800));
    }

    #[test]
    fn net_dev_skips_loopback_and_tunnels() {
        let text = "h1\nh2\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  wlan0: 2000 9 0 0 0 0 0 0 300 4 0 0 0 0 0 0\n   wg0: 50 1 0 0 0 0 0 0 50 1 0 0 0 0 0 0\n docker0: 999 0 0 0 0 0 0 0 888 0 0 0 0 0 0 0\n  vethab12: 777 0 0 0 0 0 0 0 666 0 0 0 0 0 0 0\n tailscale0: 111 0 0 0 0 0 0 0 222 0 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(text, |_| false), (2000, 300));
    }
}
