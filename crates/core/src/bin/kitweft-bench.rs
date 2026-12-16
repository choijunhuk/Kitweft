//! Reproducible headless measurements on generated local fixtures.
use kitweft_core::{catalog, document::Document, search};
use serde_json::{Value, json};
#[path = "common/machine.rs"]
mod machine;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const PROJECTS: usize = 1_024;
const ITERATIONS: usize = 20;
const DOCUMENT_MIB: usize = 2;
const REGRESSION_RATIO: f64 = 1.35;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> io::Result<Self> {
        let base = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let path = base.join(format!(
                "kitweft-bench-{}-{stamp}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("Could not reserve benchmark fixture"))
    }
    fn root(&self) -> &Path {
        &self.0
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // The directory was reserved by this run under the system temporary folder.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn percentile(sorted: &[u64], numerator: usize) -> u64 {
    let index = (sorted.len() * numerator).div_ceil(100).saturating_sub(1);
    sorted[index]
}
fn sample(mut operation: impl FnMut() -> io::Result<()>) -> io::Result<Value> {
    for _ in 0..3 {
        operation()?;
    }
    let mut elapsed = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let start = Instant::now();
        operation()?;
        elapsed.push(start.elapsed().as_nanos().min(u64::MAX as u128) as u64);
    }
    elapsed.sort_unstable();
    Ok(
        json!({"p50_ns":percentile(&elapsed,50),"p95_ns":percentile(&elapsed,95),"samples_ns":elapsed}),
    )
}
fn fixture_projects(root: &Path) -> io::Result<()> {
    let source = "pub fn solve() { let message = \"한글🦀 sample\"; println!(\"{message}\"); }\n";
    for index in 0..PROJECTS {
        let project = root.join(format!("project-{index:04}"));
        fs::create_dir(&project)?;
        fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"generated\"\n",
        )?;
        fs::write(
            project.join("main.rs"),
            if index == 0 {
                "pub fn solve() { let marker = \"🦀needle\"; }\n"
            } else {
                source
            },
        )?;
    }
    Ok(())
}
fn large_document() -> String {
    let pattern = "한글🦀 sample UTF-8 line 0123456789\n";
    pattern.repeat(DOCUMENT_MIB * 1024 * 1024 / pattern.len())
}
fn compare(current: &Value, old: &Value) -> io::Result<(Value, bool)> {
    if !old["schema"].is_u64()
        || !old["fixture"].is_object()
        || !old["machine"].is_object()
        || !old["metrics"].is_object()
    {
        return Err(io::Error::other("Invalid benchmark baseline"));
    }
    if old["schema"] != current["schema"]
        || old["fixture"] != current["fixture"]
        || old["machine"] != current["machine"]
    {
        return Ok((
            json!({"status":"incomparable","reason":"Machine or fixture differs"}),
            false,
        ));
    }
    let mut ratios = serde_json::Map::new();
    let mut failed = false;
    for name in [
        "catalog_scan",
        "workspace_search",
        "utf8_buffer_insert",
        "document_open_save",
    ] {
        let old_p95 = old["metrics"][name]["p95_ns"]
            .as_u64()
            .ok_or_else(|| io::Error::other("Baseline metric missing"))?;
        if old_p95 == 0 {
            return Err(io::Error::other("Baseline p95 must be positive"));
        }
        let next = current["metrics"][name]["p95_ns"]
            .as_u64()
            .ok_or_else(|| io::Error::other("Current metric missing"))?;
        let ratio = next as f64 / old_p95 as f64;
        failed |= ratio > REGRESSION_RATIO;
        ratios.insert(name.into(),json!({"baseline_p95_ns":old_p95,"current_p95_ns":next,"ratio":ratio,"regressed":ratio>REGRESSION_RATIO}));
    }
    Ok((
        json!({"status":if failed{"regressed"}else{"within_threshold"},"threshold_ratio":REGRESSION_RATIO,"metrics":ratios}),
        failed,
    ))
}
fn run() -> io::Result<(Value, bool)> {
    let mut baseline: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--baseline" {
            baseline = Some(
                args.next()
                    .map(PathBuf::from)
                    .ok_or_else(|| io::Error::other("--baseline needs a JSON path"))?,
            );
        } else {
            return Err(io::Error::other("Usage: kitweft-bench [--baseline FILE]"));
        }
    }
    let fixture = Fixture::new()?;
    fixture_projects(fixture.root())?;
    let document = fixture.root().join("large.txt");
    let original = large_document();
    fs::write(&document, &original)?;
    let middle = original.floor_char_boundary(original.len() / 2);
    let middle = original[..middle]
        .char_indices()
        .last()
        .map_or(0, |(i, _)| i);
    let catalog = sample(|| {
        let result = catalog::scan(fixture.root())?;
        if result.items.len() < PROJECTS + 1 || result.limited {
            return Err(io::Error::other("Project scan did not cover the fixture"));
        }
        Ok(())
    })?;
    let search = sample(|| {
        let result = search::search(fixture.root(), "🦀needle")?;
        if result.hits.len() != 1 || result.limited {
            return Err(io::Error::other("Search missed generated projects"));
        }
        Ok(())
    })?;
    let edit = sample(|| {
        let text = kitweft_core::document::splice(&original, middle..middle, "🦀")
            .ok_or_else(|| io::Error::other("Fixture edit is not on a UTF-8 boundary"))?;
        std::hint::black_box(&text);
        Ok(())
    })?;
    let mut marker = false;
    let mut replacement_len = original[middle..].chars().next().unwrap().len_utf8();
    let save = sample(|| {
        let mut doc = Document::open(fixture.root(), &document)?;
        let mut text = doc.text().to_owned();
        text.replace_range(
            middle..middle + replacement_len,
            if marker { "A" } else { "B" },
        );
        marker = !marker;
        replacement_len = 1;
        doc.save(&text)?;
        if fs::read_to_string(&document)? != text {
            return Err(io::Error::other("Saved document content differs"));
        }
        Ok(())
    })?;
    let measured = json!({
        "schema": 3,
        "fixture": {"projects": PROJECTS, "document_bytes": original.len(), "iterations": ITERATIONS},
        "machine": machine::machine(),
        "metrics": {"catalog_scan": catalog, "workspace_search": search, "utf8_buffer_insert": edit, "document_open_save": save},
        "scope": "headless Rust paths only; GUI startup, renderer, language servers and AI processes are not measured"
    });
    let (comparison, failed) = if let Some(path) = baseline {
        if fs::metadata(&path)?.len() > 4 * 1024 * 1024 {
            return Err(io::Error::other("Baseline exceeds 4 MiB"));
        }
        let old: Value = serde_json::from_slice(&fs::read(path)?)?;
        compare(&measured, &old)?
    } else {
        (json!({"status":"no_baseline"}), false)
    };
    let mut result = measured;
    result["comparison"] = comparison;
    Ok((result, failed))
}
fn main() {
    if std::env::args_os().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "Usage: kitweft-bench [--baseline FILE]\nMeasures generated headless fixtures and writes JSON to stdout."
        );
        return;
    }
    match run() {
        Ok((report, failed)) => {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            if failed {
                std::process::exit(2);
            }
        }
        Err(error) => {
            eprintln!("Benchmark failed: {error}");
            std::process::exit(1);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "release-only measurement on a disposable workspace"]
    fn search_with_saved_permissions() {
        use kitweft_core::policy::{Action, Rules};
        const CHILD: &str = "KITWEFT_BENCH_POLICY_HOME";
        let Some(home) = std::env::var_os(CHILD) else {
            let fixture = Fixture::new().unwrap();
            let home = fixture.root().canonicalize().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "tests::search_with_saved_permissions",
                    "--nocapture",
                ])
                .env(CHILD, &home)
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .status()
                .unwrap();
            assert!(status.success());
            assert!(home.join("measured").is_file());
            return;
        };
        let home = PathBuf::from(home);
        assert_eq!(
            home.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            home.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("kitweft-bench-")
        );
        assert_eq!(std::env::var_os("HOME").unwrap(), home);
        let root = home.join("work");
        fs::create_dir(&root).unwrap();
        fixture_projects(&root).unwrap();
        let measure = || {
            sample(|| {
                let result = search::search(&root, "🦀needle")?;
                assert_eq!(result.hits.len(), 1);
                assert!(!result.limited);
                Ok(())
            })
            .unwrap()
        };
        let plain = measure();
        let rules = Rules::load(&root)
            .unwrap()
            .toggle(Action::EditorWrite)
            .unwrap();
        let restricted = measure();
        let blocked = rules.toggle(Action::EditorRead).unwrap();
        assert_eq!(
            search::search(&root, "🦀needle").err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        blocked.toggle(Action::EditorRead).unwrap();
        assert_eq!(search::search(&root, "🦀needle").unwrap().hits.len(), 1);
        println!(
            "{}",
            json!({"projects":PROJECTS,"iterations":ITERATIONS,"plain":plain,"saved_permissions":restricted})
        );
        fs::write(home.join("measured"), b"ok").unwrap();
    }
    #[test]
    fn comparable_baselines_flag_regressions() {
        let metrics = serde_json::json!({"catalog_scan":{"p95_ns":100},"workspace_search":{"p95_ns":100},"utf8_buffer_insert":{"p95_ns":100},"document_open_save":{"p95_ns":100}});
        let old = serde_json::json!({"schema":1,"fixture":{"projects":1024},"machine":{"arch":"test"},"metrics":metrics});
        let mut slow = old.clone();
        slow["metrics"]["workspace_search"]["p95_ns"] = serde_json::json!(200);
        let (result, failed) = compare(&slow, &old).unwrap();
        assert!(failed);
        assert_eq!(result["status"], "regressed");
        assert_eq!(result["metrics"]["workspace_search"]["regressed"], true);
        slow["machine"]["arch"] = serde_json::json!("different");
        let (result, failed) = compare(&slow, &old).unwrap();
        assert!(!failed);
        assert_eq!(result["status"], "incomparable");
        let mut invalid = old.clone();
        invalid["metrics"]["workspace_search"]["p95_ns"] = serde_json::json!(0);
        assert!(compare(&old, &invalid).is_err());
        assert!(compare(&old, &json!({})).is_err());
    }
    #[test]
    fn nearest_rank_percentiles_are_stable() {
        let data = (1..=20).collect::<Vec<_>>();
        assert_eq!(percentile(&data, 50), 10);
        assert_eq!(percentile(&data, 95), 19);
    }
}
