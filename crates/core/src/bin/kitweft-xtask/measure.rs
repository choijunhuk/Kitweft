//! Explicit desktop release probe. Only the measured child receives simulated input.
use super::*;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader},
    process::Child,
    sync::mpsc,
    thread,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
fn wait(child: &mut Child, seconds: u64) -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("Probe exited with {status}")))
            };
        }
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn cpu(value: &str) -> Option<f64> {
    let (days, clock) = value.split_once('-').unwrap_or(("0", value));
    let mut seconds = 0.;
    for part in clock.split(':') {
        seconds = seconds * 60. + part.parse::<f64>().ok()?;
    }
    let n = days.parse::<u32>().ok()? as f64 * 86400. + seconds;
    (n.is_finite() && n >= 0.).then_some(n)
}

struct Sample {
    owned: u64,
    total: u64,
    cpu: HashMap<u32, f64>,
}

fn sample(root: u32, output: &str) -> io::Result<Sample> {
    let mut rows = HashMap::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for line in output.lines() {
        let mut fields = line.split_whitespace();
        let Some(pid) = fields.next().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let Some(parent) = fields.next().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let Some(rss) = fields.next().and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        let Some(time) = fields.next().and_then(cpu) else {
            continue;
        };
        let Some(name) = fields
            .next_back()
            .and_then(|n| Path::new(n).file_name())
            .and_then(|n| n.to_str())
        else {
            continue;
        };
        rows.insert(pid, (rss * 1024, time, name));
        children.entry(parent).or_default().push(pid);
    }
    if !rows.contains_key(&root) {
        return Err(io::Error::other("Missing measured process"));
    }
    let mut tree = vec![root];
    let mut seen = HashSet::new();
    let mut result = Sample {
        owned: 0,
        total: 0,
        cpu: HashMap::new(),
    };
    while let Some(pid) = tree.pop() {
        if !seen.insert(pid) {
            continue;
        }
        let (bytes, time, name) = rows[&pid];
        result.total += bytes;
        if pid == root || matches!(name, "kitweft-supervise" | "kitweft-flow" | "kitweft-vault") {
            result.owned += bytes;
            result.cpu.insert(pid, time);
        }
        tree.extend(children.remove(&pid).unwrap_or_default());
    }
    Ok(result)
}

fn read_sample(root: u32) -> io::Result<Sample> {
    let mut ps = Process(
        Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,rss=,time=,comm="])
            .env("LC_ALL", "C")
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let stdout = ps.0.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        stdout.take(16 * 1024 * 1024).read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    });
    wait(&mut ps.0, 2)?;
    let bytes = reader
        .join()
        .map_err(|_| io::Error::other("ps reader interrupted"))??;
    if bytes.len() >= 16 * 1024 * 1024 {
        return Err(io::Error::other("Process list too large"));
    }
    sample(root, &String::from_utf8_lossy(&bytes))
}

fn idle(pid: u32) -> io::Result<Value> {
    thread::sleep(Duration::from_secs(5));
    let mut prior = read_sample(pid)?.cpu;
    let start = Instant::now();
    let (mut own, mut total, mut usage) = (0u64, 0u64, 0.);
    for second in 1..=60 {
        thread::sleep(Duration::from_secs(second).saturating_sub(start.elapsed()));
        let current = read_sample(pid)?;
        own += current.owned;
        total += current.total;
        for (&key, &time) in &current.cpu {
            usage += (time - prior.get(&key).copied().unwrap_or(0.)).max(0.);
        }
        prior = current.cpu;
    }
    let elapsed = start.elapsed().as_secs_f64();
    if !(60.0..=62.0).contains(&elapsed) {
        return Err(io::Error::other("Sampling interrupted"));
    }
    Ok(
        json!({"seconds":elapsed,"samples":60,"mean_rss_bytes":own as f64/60.,"tree_mean_rss_bytes":total as f64/60.,"sampled_cpu_percent":usage*100./elapsed}),
    )
}
struct Trial {
    ready: f64,
    open: f64,
    close: f64,
    idle: Value,
}
fn frame_ms(line: &str, wanted: &str) -> io::Result<f64> {
    let ns = line
        .strip_prefix(wanted)
        .and_then(|s| s.strip_prefix(' '))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1..=20_000_000_000).contains(n))
        .ok_or_else(|| {
            io::Error::other("Invalid desktop timing marker. Rebuild the startup probe.")
        })?;
    Ok(ns as f64 / 1_000_000.)
}
fn measure(exe: &Path, folder: &Path, home: &Path, with_idle: bool) -> io::Result<Trial> {
    let project = folder.join("project");
    let mut cmd = Command::new(exe);
    cmd.arg(&project)
        .current_dir(&project)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("KITWEFT_PROBE_SECONDS", if with_idle { "70" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let start = Instant::now();
    let mut child = Process(cmd.spawn()?);
    let stdout = child.0.stdout.take().expect("piped stdout");
    let (send, recv) = mpsc::sync_channel(2);
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.starts_with("KITWEFT_") && send.send((line, start.elapsed())).is_err() {
                break;
            }
        }
    });
    let marker = |wanted: &str, timeout| {
        let (line, elapsed) = recv
            .recv_timeout(Duration::from_secs(timeout))
            .map_err(|e| {
                io::Error::other(format!(
                    "Missing {wanted} ({e}). Build with --features startup-probe."
                ))
            })?;
        Ok::<_, io::Error>((elapsed.as_secs_f64() * 1000., frame_ms(&line, wanted)?))
    };
    let (ready, open) = marker("KITWEFT_INPUT_READY", 20)?;
    let (_, close) = marker("KITWEFT_IDLE_START", 5)?;
    let metrics = if with_idle {
        idle(child.0.id())?
    } else {
        Value::Null
    };
    wait(&mut child.0, 12)?;
    Ok(Trial {
        ready,
        open,
        close,
        idle: metrics,
    })
}
fn summary(values: &[f64]) -> Value {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let median = (sorted[(n - 1) / 2] + sorted[n / 2]) / 2.;
    json!({"ms":values,"median_ms":median,"p95_ms":sorted[(95*n).div_ceil(100)-1]})
}

fn comparison(old: &Value, new: &Value) -> io::Result<Value> {
    let invalid = || {
        io::Error::other("Expected matching device, OS release, warm sample count and idle mode")
    };
    let entries = |report: &Value| match report.get("project_entries") {
        None => Ok(0),
        Some(value) => value.as_u64().filter(|n| *n <= 30000).ok_or_else(invalid),
    };
    if entries(old)? != entries(new)? {
        return Err(io::Error::other("Use matching project entry counts"));
    }
    if !old["machine"].is_object()
        || old["machine"]["memory_mib"]
            .as_u64()
            .is_none_or(|size| size == 0)
        || old["machine"]["gpu"].as_array().is_none_or(|gpus| {
            gpus.is_empty() || gpus.iter().any(|v| v.as_str().is_none_or(str::is_empty))
        })
        || old["machine"]["cpu_model"]
            .as_str()
            .is_none_or(|s| s.is_empty() || s == "unknown")
        || ["machine", "system", "release", "arch"]
            .iter()
            .any(|k| old[*k] != new[*k])
        || ["system", "release", "arch"]
            .iter()
            .any(|k| old[*k].as_str().is_none_or(str::is_empty))
        || old.get("idle").is_none()
        || new.get("idle").is_none()
        || old["idle"].is_null() != new["idle"].is_null()
    {
        return Err(invalid());
    }
    let samples = |v: &Value, series: &str| -> io::Result<Vec<f64>> {
        v[series]["ms"]
            .as_array()
            .filter(|a| (1..=30).contains(&a.len()))
            .ok_or_else(invalid)?
            .iter()
            .map(|n| {
                n.as_f64()
                    .filter(|v| *v > 0. && *v <= 20_000.)
                    .ok_or_else(invalid)
            })
            .collect()
    };
    let mut result = json!({});
    let mut skipped = Vec::new();
    for series in ["warm", "fresh_profile", "palette_open", "palette_close"] {
        if series != "warm" && (old.get(series).is_none() || new.get(series).is_none()) {
            if old.get(series).is_some() || new.get(series).is_some() {
                skipped.push(series);
            }
            continue;
        }
        let before = samples(old, series)?;
        let after = samples(new, series)?;
        if before.len() != after.len() {
            return Err(invalid());
        }
        let (a, b) = (summary(&before), summary(&after));
        let target = if series == "warm" {
            &mut result
        } else {
            &mut result[series]
        };
        for key in ["median_ms", "p95_ms"] {
            target[key] = json!(b[key].as_f64().unwrap() - a[key].as_f64().unwrap());
        }
    }
    if !skipped.is_empty() {
        result["not_compared"] = json!(skipped);
    }
    if !old["idle"].is_null() {
        for v in [old, new] {
            if v["idle"]["samples"] != 60
                || !v["idle"]["seconds"]
                    .as_f64()
                    .is_some_and(|t| (60.0..=62.0).contains(&t))
            {
                return Err(invalid());
            }
        }
        for key in [
            "mean_rss_bytes",
            "tree_mean_rss_bytes",
            "sampled_cpu_percent",
        ] {
            let metric = |v: &Value| {
                v["idle"][key]
                    .as_f64()
                    .filter(|n| *n >= 0.)
                    .ok_or_else(invalid)
            };
            result[key] = json!(metric(new)? - metric(old)?);
        }
    }
    Ok(result)
}

fn load(path: &Path) -> io::Result<Value> {
    use std::io::Read;
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Expected regular report file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(io::Error::other("Report exceeds 64 KiB"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> io::Result<()> {
    let mut count = 5;
    let mut with_idle = false;
    let mut fresh_count = 0;
    let mut entries = 0;
    let mut first_arg = true;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--compare") if first_arg => {
                let paths = args.collect::<Vec<_>>();
                let [old, new] = paths.as_slice() else {
                    return Err(io::Error::other("Use --compare BEFORE.json AFTER.json"));
                };
                let delta = comparison(&load(Path::new(old))?, &load(Path::new(new))?)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"change":delta}))?
                );
                return Ok(());
            }
            Some("--warm") => {
                count = args
                    .next()
                    .and_then(|n| n.to_str()?.parse::<usize>().ok())
                    .filter(|n| (1..=30).contains(n))
                    .ok_or_else(|| io::Error::other("Use --warm 1..30"))?
            }
            Some("--entries") => {
                entries = args
                    .next()
                    .and_then(|n| n.to_str()?.parse::<usize>().ok())
                    .filter(|n| *n <= 30000)
                    .ok_or_else(|| io::Error::other("Use --entries 0..30000"))?
            }
            Some("--fresh") => {
                fresh_count = args
                    .next()
                    .and_then(|n| n.to_str()?.parse::<usize>().ok())
                    .filter(|n| (1..=30).contains(n))
                    .ok_or_else(|| io::Error::other("Use --fresh 1..30"))?
            }
            Some("--idle") => with_idle = true,
            _ => {
                return Err(io::Error::other(
                    "Usage: cargo xtask measure [--warm 1..30] [--fresh 1..30] [--entries 0..30000] [--idle] | --compare BEFORE.json AFTER.json",
                ));
            }
        }
        first_arg = false;
    }

    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(io::Error::other(
            "Native measurement requires macOS or Linux",
        ));
    }
    let exe = env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("Missing target folder"))?
        .join("release/kitweft-desktop");
    let uname = |arg: &str| -> io::Result<String> {
        let out = Command::new("/usr/bin/uname").arg(arg).output()?;
        if !out.status.success() {
            return Err(io::Error::other("uname failed"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let dir = env::temp_dir()
        .canonicalize()?
        .join(format!("kw-measure-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = (|| {
        let project = dir.join("project");
        fs::create_dir(&project)?;
        for index in 0..entries {
            fs::write(project.join(format!("item-{index:05}.txt")), b"fixture\n")?;
        }
        let home = dir.join("home");
        fs::create_dir(&home)?;
        let first = measure(&exe, &dir, &home, false)?.ready;
        let mut warm = Vec::new();
        let mut opens = Vec::new();
        let mut closes = Vec::new();
        let mut metrics = Value::Null;
        for index in 1..=count {
            let trial = measure(&exe, &dir, &home, with_idle && index == count)
                .map_err(|e| io::Error::other(format!("Warm trial {index} of {count}: {e}")))?;
            warm.push(trial.ready);
            opens.push(trial.open);
            closes.push(trial.close);
            metrics = trial.idle;
        }
        let mut report = json!({"project_entries":entries,"machine":super::machine::machine(),"system":uname("-s")?,"release":uname("-r")?,"arch":uname("-m")?,"first_ms":first,"warm":summary(&warm),"palette_open":summary(&opens),"palette_close":summary(&closes),"idle":metrics,"cold":"not measured"});
        if fresh_count > 0 {
            let mut samples = Vec::with_capacity(fresh_count);
            for i in 0..fresh_count {
                let fresh = dir.join(format!("fresh-{i}"));
                fs::create_dir(&fresh)?;
                samples.push(measure(&exe, &dir, &fresh, false)?.ready);
            }
            report["fresh_profile"] = summary(&samples);
        }
        println!("{}", serde_json::to_string_pretty(&report)?);
        Ok::<_, io::Error>(())
    })();
    let cleanup = fs::remove_dir_all(&dir);
    result.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_timings_are_bounded_and_compared_from_raw_samples() {
        assert_eq!(frame_ms("OPEN 1750000", "OPEN").unwrap(), 1.75);
        for line in ["OPEN", "CLOSE 10", "OPEN 0", "OPEN -1", "OPEN 20000000001"] {
            assert!(frame_ms(line, "OPEN").is_err())
        }
        let old = json!({"machine":{"cpu_model":"test","gpu":["one"],"memory_mib":8192},"system":"t","arch":"a","release":"1","warm":{"ms":[10,20]},"palette_open":{"ms":[1,2]},"fresh_profile":{"ms":[100,90]},"idle":null});
        let mut new = old.clone();
        new["palette_open"] = json!({"ms":[4,5],"p95_ms":800});
        new["fresh_profile"]["ms"] = json!([80, 90]);
        let result = comparison(&old, &new).unwrap();
        assert_eq!(result["palette_open"]["p95_ms"], 3.);
        assert_eq!(result["fresh_profile"]["median_ms"], -10.);
        new.as_object_mut().unwrap().remove("palette_open");
        assert_eq!(
            comparison(&old, &new).unwrap()["not_compared"],
            json!(["palette_open"])
        );
        new["fresh_profile"]["ms"] = json!([80]);
        assert!(comparison(&old, &new).is_err());
    }
    #[test]
    fn comparisons_recompute_percentiles_and_refuse_mixed_devices() {
        let old = json!({"machine":{"cpu_model":"test","gpu":["one"],"memory_mib":8192},"system":"test","arch":"arm","release":"1","warm":{"ms":[10,20,30]},"idle":null});
        let mut new = old.clone();
        new["warm"] = json!({"ms":[30,60,10],"p95_ms":1});
        assert_eq!(
            comparison(&old, &new).unwrap(),
            json!({"median_ms":10.0,"p95_ms":30.0})
        );
        new["project_entries"] = json!(10000);
        assert!(comparison(&old, &new).is_err());
        new["project_entries"] = json!(0);
        assert!(comparison(&old, &new).is_ok());
        new["machine"]["gpu"] = json!(["two"]);
        assert!(comparison(&old, &new).is_err());
        new = old.clone();
        new["warm"]["ms"] = json!([]);
        assert!(comparison(&old, &new).is_err());
        let mut old = old;
        old["idle"] = json!({"samples":60,"seconds":60.1,"mean_rss_bytes":101,"tree_mean_rss_bytes":108,"sampled_cpu_percent":1.5});
        new = old.clone();
        new["idle"]["mean_rss_bytes"] = json!(99);
        assert_eq!(comparison(&old, &new).unwrap()["mean_rss_bytes"], -2.);
        new["idle"]["samples"] = json!(1);
        assert!(comparison(&old, &new).is_err());
    }
    #[test]
    fn nearest_rank_and_median() {
        let rows = (1..=20).rev().map(f64::from).collect::<Vec<_>>();
        let stats = summary(&rows);
        assert_eq!(stats["median_ms"], 10.5);
        assert_eq!(stats["p95_ms"], 19.0);
        assert_eq!(summary(&[3.0])["median_ms"], 3.);
    }
    #[test]
    fn descendant_accounting_and_day_rollover() {
        let rows = "7 6 300 0:01.00 /bin/lsp\n6 2 100 0:00.02 /path with spaces/kitweft-supervise\n2 1 1500 1-00:02:00 /bin/kitweft-desktop\n8 1 1400 0:00.00 /bin/unrelated";
        let values = sample(2, rows).unwrap();
        assert_eq!((values.owned, values.total), (1600 * 1024, 1900 * 1024));
        assert_eq!(values.cpu, HashMap::from([(2, 86520.), (6, 0.02)]));
        assert!(sample(99, rows).is_err());
    }
}
