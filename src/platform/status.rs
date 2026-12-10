//! What the status bar shows: the local time, the battery and the controllers.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Local hours and minutes.
    pub clock: Option<(u8, u8)>,
    pub battery: Option<Battery>,
    pub gamepads: usize,
}

impl Status {
    /// Reads the clock and the battery.
    pub fn read(gamepads: usize) -> Status {
        Status { clock: local_time(), battery: battery(), gamepads }
    }

    pub fn time_text(&self) -> String {
        self.clock.map(|(h, m)| format!("{h:02}:{m:02}")).unwrap_or_default()
    }
}

#[cfg(unix)]
fn local_time() -> Option<(u8, u8)> {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        Some((tm.tm_hour as u8, tm.tm_min as u8))
    }
}

#[cfg(windows)]
fn local_time() -> Option<(u8, u8)> {
    /// Win32's SYSTEMTIME.
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut t = SystemTime::default();
    // The local time, with the time zone and daylight saving applied.
    unsafe { GetLocalTime(&mut t) };
    Some((t.hour as u8, t.minute as u8))
}

#[cfg(not(any(unix, windows)))]
fn local_time() -> Option<(u8, u8)> {
    // No time zone to read here: UTC.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(((secs / 3600 % 24) as u8, (secs / 60 % 60) as u8))
}

#[cfg(target_os = "linux")]
fn read_battery_sysfs() -> Option<Battery> {
    let dir = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in dir.flatten() {
        let p = entry.path();
        let read = |name: &str| std::fs::read_to_string(p.join(name)).map(|s| s.trim().to_string()).ok();
        if read("type").as_deref() != Some("Battery") {
            continue;
        }
        let percent = read("capacity").and_then(|c| c.parse::<u8>().ok())?;
        let charging = matches!(read("status").as_deref(), Some("Charging" | "Full"));
        return Some(Battery { percent: percent.min(100), charging });
    }
    None
}

/// Spawns the background battery reader early (no-op off Linux) so the first
/// PMIC sysfs read overlaps with window initialization instead of blocking
/// Frame 0.
pub fn prewarm_battery() {
    #[cfg(target_os = "linux")]
    let _ = battery();
}

/// Polls `/sys/class/power_supply` on a background thread so PMIC I2C reads
/// (~30–40 ms on RK3326 handhelds) never stall the render loop or Frame 0.
#[cfg(target_os = "linux")]
fn battery() -> Option<Battery> {
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::OnceLock;
    static CACHE: OnceLock<&'static AtomicU16> = OnceLock::new();
    let encode = |b: Option<Battery>| match b {
        None => 0u16,
        Some(b) => 1 | ((b.charging as u16) << 1) | ((b.percent.min(100) as u16) << 2),
    };
    let slot = *CACHE.get_or_init(|| {
        let cell: &'static AtomicU16 = Box::leak(Box::new(AtomicU16::new(0)));
        let _ = std::thread::Builder::new().name("rayui-battery".into()).spawn(move || loop {
            cell.store(encode(read_battery_sysfs()), Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        cell
    });
    let raw = slot.load(Ordering::Relaxed);
    if raw == 0 {
        None
    } else {
        Some(Battery { percent: ((raw >> 2) & 0x7f) as u8, charging: (raw & 2) != 0 })
    }
}

#[cfg(not(target_os = "linux"))]
fn battery() -> Option<Battery> {
    None
}
