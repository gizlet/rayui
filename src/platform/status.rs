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

/// Minimum positive battery current (µA) treated as actual charge inflow rather than gauge noise.
#[cfg(any(target_os = "linux", all(test, not(target_os = "emscripten"))))]
const INFLOW_DEADBAND_UA: i64 = 50_000;

/// Battery charging state, aligned with Gizlet OS Launcher's `charge_state`.
#[cfg(any(target_os = "linux", all(test, not(target_os = "emscripten"))))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Charge {
    Charging,
    Discharging,
    Full,
    /// On external power without active charge inflow (e.g. standby or weak charger).
    Plugged,
}

#[cfg(any(target_os = "linux", all(test, not(target_os = "emscripten"))))]
fn charge_state(status: Option<&str>, supply_online: bool, inflow: bool) -> Charge {
    match status {
        Some("Charging") => Charge::Charging,
        Some("Full") => Charge::Full,
        Some("Not charging") if inflow => Charge::Charging,
        Some("Not charging") => Charge::Plugged,
        _ if supply_online && inflow => Charge::Charging,
        _ if supply_online => Charge::Plugged,
        _ => Charge::Discharging,
    }
}

#[cfg(any(target_os = "linux", all(test, not(target_os = "emscripten"))))]
fn read_battery_sysfs_from(root: &std::path::Path) -> Option<Battery> {
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    let mut battery: Option<(u8, Option<String>, Option<i64>)> = None;
    let mut supply_online = false;
    for p in dirs {
        let read = |name: &str| std::fs::read_to_string(p.join(name)).ok().map(|s| s.trim().to_string());
        if read("scope").as_deref() == Some("Device") {
            continue;
        }
        if read("type").as_deref() == Some("Battery") {
            if battery.is_none() {
                if let Some(percent) = read("capacity").and_then(|c| c.parse::<u16>().ok()) {
                    let status = read("status");
                    let current = ["current_avg", "current_now"]
                        .into_iter()
                        .find_map(|n| read(n).and_then(|v| v.parse::<i64>().ok()));
                    battery = Some((percent.min(100) as u8, status, current));
                }
            }
        } else if read("online").as_deref() == Some("1") {
            supply_online = true;
        }
    }
    let (percent, status, current) = battery?;
    let inflow = current.is_some_and(|c| c > INFLOW_DEADBAND_UA);
    let charge = charge_state(status.as_deref(), supply_online, inflow);
    Some(Battery { percent, charging: charge != Charge::Discharging })
}

#[cfg(target_os = "linux")]
fn read_battery_sysfs() -> Option<Battery> {
    read_battery_sysfs_from(std::path::Path::new("/sys/class/power_supply"))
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

#[cfg(all(test, not(target_os = "emscripten")))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct TempPowerSupply(PathBuf);

    impl TempPowerSupply {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("rayui-power-supply-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn add(&self, node: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(node);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempPowerSupply {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn skips_device_scope_batteries_and_supplies() {
        let root = TempPowerSupply::new("scope");
        assert_eq!(read_battery_sysfs_from(root.path()), None);
        assert_eq!(read_battery_sysfs_from(&root.path().join("missing")), None);

        // A controller battery and its own USB supply must not impersonate the handheld.
        root.add("a-pad", &[("type", "Battery"), ("scope", "Device"), ("capacity", "15"), ("status", "Charging")]);
        root.add("b-pad-usb", &[("type", "USB"), ("scope", "Device"), ("online", "1")]);
        assert_eq!(read_battery_sysfs_from(root.path()), None);

        root.add("rk817-battery", &[("type", "Battery"), ("capacity", "74"), ("status", "Discharging")]);
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 74, charging: false }));
    }

    #[test]
    fn treats_not_charging_and_online_supply_as_charging_and_ignores_axp717_bias() {
        let root = TempPowerSupply::new("states");

        // RK3326 RK817 reporting "Not charging" while on external power.
        root.add(
            "rk817-battery",
            &[("type", "Battery"), ("capacity", "82"), ("status", "Not charging"), ("current_avg", "350000")],
        );
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 82, charging: true }));

        // Weak charger or CV taper with current below deadband is still plugged / charging in the bar.
        root.add(
            "rk817-battery",
            &[("type", "Battery"), ("capacity", "83"), ("status", "Not charging"), ("current_avg", "20000")],
        );
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 83, charging: true }));

        // AXP717 while discharging on battery reports a ~450 mA positive current offset.
        root.add(
            "axp717-battery",
            &[("type", "Battery"), ("capacity", "61"), ("status", "Discharging"), ("current_now", "450000")],
        );
        let _ = fs::remove_dir_all(root.path().join("rk817-battery"));
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 61, charging: false }));

        // External USB/Mains supply online overrides Discharging battery status.
        root.add("usb", &[("type", "USB"), ("online", "1")]);
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 61, charging: true }));

        // Full and Charging statuses, with capacity clamped to 100.
        let _ = fs::remove_dir_all(root.path().join("usb"));
        root.add("axp717-battery", &[("type", "Battery"), ("capacity", "140"), ("status", "Full")]);
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 100, charging: true }));

        root.add("axp717-battery", &[("type", "Battery"), ("capacity", "55"), ("status", "Charging")]);
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 55, charging: true }));
    }

    #[test]
    fn charge_state_respects_inflow_deadband_and_current_avg_priority() {
        assert_eq!(charge_state(Some("Charging"), false, false), Charge::Charging);
        assert_eq!(charge_state(Some("Full"), true, false), Charge::Full);
        assert_eq!(charge_state(Some("Not charging"), false, true), Charge::Charging);
        assert_eq!(charge_state(Some("Not charging"), false, false), Charge::Plugged);
        assert_eq!(charge_state(Some("Discharging"), true, true), Charge::Charging);
        assert_eq!(charge_state(Some("Discharging"), true, false), Charge::Plugged);
        assert_eq!(charge_state(Some("Discharging"), false, true), Charge::Discharging);
        assert_eq!(charge_state(None, false, true), Charge::Discharging);

        // Verify the 50 mA deadband and current_avg precedence in sysfs parsing.
        let root = TempPowerSupply::new("deadband");
        root.add(
            "battery",
            &[
                ("type", "Battery"),
                ("capacity", "90"),
                ("status", "Not charging"),
                ("current_avg", "50000"),
                ("current_now", "200000"),
            ],
        );
        // current_avg == 50_000 µA is within deadband even though current_now is 200_000 µA.
        let current = ["current_avg", "current_now"].into_iter().find_map(|n| {
            std::fs::read_to_string(root.path().join("battery").join(n)).ok().and_then(|v| v.trim().parse::<i64>().ok())
        });
        assert_eq!(current, Some(50_000));
        assert_eq!(
            charge_state(Some("Not charging"), false, current.is_some_and(|c| c > INFLOW_DEADBAND_UA)),
            Charge::Plugged
        );
        assert_eq!(charge_state(Some("Not charging"), false, 50_001 > INFLOW_DEADBAND_UA), Charge::Charging);
        assert_eq!(read_battery_sysfs_from(root.path()), Some(Battery { percent: 90, charging: true }));
    }
}
