use serde_json::{Value, json};
#[cfg(target_os = "macos")]
use std::process::Command;
fn cpu_model() -> String {
    #[cfg(target_os = "macos")]
    if let Ok(out) = Command::new("/usr/sbin/sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout).trim().to_owned();
    }
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
        return linux_cpu(&text);
    }
    #[cfg(windows)]
    if let Ok(value) = std::env::var("PROCESSOR_IDENTIFIER") {
        return value;
    }
    "unknown".into()
}

#[cfg(any(test, target_os = "linux"))]
fn linux_cpu(text: &str) -> String {
    let mut models = std::collections::BTreeSet::new();
    for block in text.split("\n\n") {
        let get = |field: &str| {
            block
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find_map(|(key, value)| (key.trim() == field).then_some(value.trim()))
        };
        if let Some(name) = get("model name") {
            models.insert(name.to_owned());
        } else if let (Some(vendor), Some(part)) = (get("CPU implementer"), get("CPU part")) {
            models.insert(format!("{vendor}:{part}"));
        }
    }
    if models.is_empty() {
        return "unknown".into();
    }
    models.into_iter().collect::<Vec<_>>().join(", ")
}

#[cfg(any(test, target_os = "macos"))]
fn models(data: &Value) -> Vec<String> {
    data["SPDisplaysDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["sppci_model"].as_str())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .collect()
}

fn graphics() -> Vec<String> {
    #[cfg(target_os = "macos")]
    if let Ok(out) = Command::new("/usr/sbin/system_profiler")
        .args(["SPDisplaysDataType", "-json", "-timeout", "5"])
        .output()
        && out.status.success()
        && let Ok(value) = serde_json::from_slice(&out.stdout)
    {
        return models(&value);
    }
    #[cfg(target_os = "linux")]
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        return entries
            .flatten()
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()?
                    .strip_prefix("card")?
                    .parse::<u32>()
                    .ok()?;
                let path = entry.path().join("device");
                let id = |key: &str| {
                    let text = std::fs::read_to_string(path.join(key)).ok()?;
                    u16::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()
                };
                Some(format!("{:04x}:{:04x}", id("vendor")?, id("device")?))
            })
            .collect();
    }
    Vec::new()
}

pub fn machine() -> Value {
    let capacity = kitweft_core::resources::sample();
    let cpu = cpu_model();
    let cpu = if cpu.len() > 256 || cpu.chars().any(char::is_control) || cpu.trim().is_empty() {
        "unknown"
    } else {
        cpu.trim()
    };
    let mut gpu = graphics();
    gpu.sort();
    json!({
        "os":std::env::consts::OS,
        "arch":std::env::consts::ARCH,
        "logical_cpus":capacity.threads,
        "cpu_model":cpu,
        "memory_mib":capacity.memory_mib,
        "gpu":if gpu.is_empty(){None}else{Some(gpu)}
    })
}
#[test]
fn arm_cluster_identifiers_exclude_serial_numbers() {
    let cpu = linux_cpu(
        "CPU implementer : 0x41\nCPU part : 0xd05\n\nCPU implementer : 0x41\nCPU part : 0xd03\nSerial : private",
    );
    assert_eq!(cpu, "0x41:0xd03, 0x41:0xd05");
    assert_eq!(
        linux_cpu("model name : Generic CPU\n\nmodel name : Generic CPU"),
        "Generic CPU"
    );
}
#[test]
fn display_inventory_keeps_only_model_names() {
    let data = json!({"SPDisplaysDataType":[{"sppci_model":"Test GPU","serial":"secret","spdisplays_ndrvs":[{"name":"private"}]},{"sppci_model":"bad\nname"},{}]});
    assert_eq!(models(&data), ["Test GPU"]);
}
