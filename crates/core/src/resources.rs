//! Per-scheduler ceilings. Lowering a ceiling never interrupts an active job.
use std::sync::atomic::{AtomicU8, Ordering};

static LIMIT: AtomicU8 = AtomicU8::new(3);

pub fn limit(default: usize) -> usize {
    default.min(LIMIT.load(Ordering::Relaxed) as usize)
}

pub fn set_limit(value: u8) {
    LIMIT.store(value.clamp(1, 3), Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug)]
pub struct Capacity {
    pub threads: usize,
    pub memory_mib: Option<u64>,
    pub on_battery: Option<bool>,
}
impl Capacity {
    pub fn suggested(self) -> u8 {
        if self.threads <= 2 || self.memory_mib.is_some_and(|v| v <= 4096) {
            1
        } else if self.threads <= 4
            || self.memory_mib.is_some_and(|v| v <= 8192)
            || self.on_battery == Some(true)
        {
            2
        } else {
            3
        }
    }
}

pub fn sample() -> Capacity {
    let (memory_mib, on_battery) = device();
    Capacity {
        threads: std::thread::available_parallelism().map_or(1, usize::from),
        memory_mib,
        on_battery,
    }
}

#[cfg(target_os = "linux")]
fn device() -> (Option<u64>, Option<bool>) {
    use std::fs;
    let memory = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|v| {
            v.lines().find_map(|line| {
                line.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        })
        .map(|kb| kb / 1024);
    (
        memory,
        linux_battery(std::path::Path::new("/sys/class/power_supply")),
    )
}

#[cfg(any(target_os = "linux", test))]
fn linux_battery(root: &std::path::Path) -> Option<bool> {
    use std::fs;
    let mut battery = None;
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = entry.path();
        if fs::read_to_string(dir.join("scope")).is_ok_and(|s| s.trim() == "Device") {
            continue;
        }
        if fs::read_to_string(dir.join("type")).is_ok_and(|s| s.trim() == "Battery")
            && let Ok(status) = fs::read_to_string(dir.join("status"))
        {
            match status.trim() {
                "Discharging" => {
                    battery = Some(true);
                    break;
                }
                "Full" | "Charging" => battery = Some(false),
                _ => {}
            }
        }
    }
    battery
}

#[cfg(target_os = "macos")]
fn device() -> (Option<u64>, Option<bool>) {
    let mut bytes = 0_u64;
    let mut len = std::mem::size_of_val(&bytes);
    // SAFETY: hw.memsize writes a single uint64 into a correctly sized output buffer.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut bytes as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    let battery = std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .env("LC_ALL", "C")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            let output = String::from_utf8_lossy(&out.stdout);
            let source = output.lines().next()?;
            if source.contains("Battery Power") {
                Some(true)
            } else if source.contains("AC Power") {
                Some(false)
            } else {
                None
            }
        });
    (
        (result == 0 && bytes > 0).then_some(bytes / 1024 / 1024),
        battery,
    )
}

#[cfg(windows)]
fn device() -> (Option<u64>, Option<bool>) {
    use windows_sys::Win32::System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    };
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: both calls receive valid writable structures, with dwLength initialized.
    let (mem_ok, power_ok) = unsafe {
        (
            GlobalMemoryStatusEx(&mut memory),
            GetSystemPowerStatus(&mut power),
        )
    };
    let battery = match (power_ok != 0, power.ACLineStatus) {
        (true, 0) => Some(true),
        (true, 1) => Some(false),
        _ => None,
    };
    (
        (mem_ok != 0).then_some(memory.ullTotalPhys / 1024 / 1024),
        battery,
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn device() -> (Option<u64>, Option<bool>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peripheral_battery_does_not_lower_system_budget() {
        let root = std::env::temp_dir().join(format!("kitweft-power-{}", std::process::id()));
        let battery = root.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        for (key, value) in [
            ("scope", "Device"),
            ("type", "Battery"),
            ("status", "Discharging"),
        ] {
            std::fs::write(battery.join(key), value).unwrap();
        }
        assert_eq!(linux_battery(&root), None);
        std::fs::write(battery.join("scope"), "System").unwrap();
        assert_eq!(linux_battery(&root), Some(true));
        std::fs::write(battery.join("status"), "Charging").unwrap();
        assert_eq!(linux_battery(&root), Some(false));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn ceilings_combine_device_constraints_without_treating_unknown_as_zero() {
        let full = Capacity {
            threads: 8,
            memory_mib: None,
            on_battery: None,
        };
        assert_eq!(full.suggested(), 3);
        assert_eq!(
            Capacity {
                on_battery: Some(true),
                ..full
            }
            .suggested(),
            2
        );
        assert_eq!(
            Capacity {
                memory_mib: Some(4096),
                ..full
            }
            .suggested(),
            1
        );
        assert_eq!(Capacity { threads: 2, ..full }.suggested(), 1);
        assert_eq!(limit(1), 1);
    }
}
