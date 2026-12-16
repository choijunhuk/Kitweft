//! Explicit offline comparison. No registry requests, package scripts or advisory downloads.
use super::*;
use std::collections::BTreeSet;

fn read_json(file: &Path, limit: u64) -> io::Result<Value> {
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(io::Error::other("Expected a bounded regular JSON file"));
    }
    let mut data = Vec::new();
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::other("JSON size limit exceeded"));
    }
    serde_json::from_slice(&data).map_err(|_| io::Error::other("Invalid JSON input"))
}

fn release(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn interval(range: &Value, version: &str) -> Option<bool> {
    if range["type"] != "SEMVER" {
        return None;
    }
    let version = release(version)?;
    let mut open = false;
    let mut matched = false;
    let mut previous = None;
    let events = range["events"].as_array()?;
    if events.is_empty() {
        return None;
    }
    for event in events {
        let fields = event.as_object()?;
        if fields.len() != 1 {
            return None;
        }
        let (kind, value) = fields.iter().next()?;
        let boundary = if kind == "introduced" && value == "0" {
            [0; 3]
        } else {
            release(value.as_str()?)?
        };
        if previous.is_some_and(|p| p > boundary) {
            return None;
        }
        previous = Some(boundary);
        match (kind.as_str(), open) {
            ("introduced", false) => {
                open = true;
                matched |= version >= boundary;
            }
            ("fixed", true) | ("last_affected", true) => {
                if version > boundary || (kind == "fixed" && version == boundary) {
                    matched = false;
                }
                open = false;
            }
            _ => return None,
        }
    }
    Some(matched)
}

fn affected(entry: &Value, version: &str) -> Option<bool> {
    let mut unknown = false;
    let mut checked = false;
    if let Some(versions) = entry.get("versions") {
        for v in versions.as_array()? {
            if v.as_str()? == version {
                return Some(true);
            }
            checked = true;
        }
    }
    if let Some(ranges) = entry.get("ranges") {
        for range in ranges.as_array()? {
            match interval(range, version) {
                Some(true) => return Some(true),
                Some(false) => checked = true,
                None => unknown = true,
            }
        }
    }
    (checked && !unknown).then_some(false)
}

#[derive(Debug)]
pub struct Review {
    pub packages: usize,
    pub uncovered: Vec<String>,
    pub skipped: usize,
    pub advisories: usize,
    pub findings: Vec<DependencyFinding>,
}

fn safe_label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 214
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@/_-.".contains(&b))
        && !crate::memory::sensitive(name)
}

fn identity(ecosystem: &str, name: &str) -> String {
    if ecosystem != "PyPI" {
        return name.to_owned();
    }
    name.split(['.', '-', '_'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase()
}

fn python_pin(line: &str) -> Option<(String, String)> {
    let (name, version) = line.split_once("==")?;
    let name = name.trim().split('[').next()?.trim();
    let version = version.trim();
    if !safe_label(name)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || version.is_empty()
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+_!".contains(&b))
    {
        return None;
    }
    Some((identity("PyPI", name), version.to_owned()))
}

pub fn check(root: &Path, file: &Path) -> io::Result<Review> {
    if !file.is_absolute() {
        return Err(io::Error::other("Choose an absolute OSV JSON file path"));
    }
    let db = read_json(file, 8 * LIMIT)?;
    let entries = db
        .as_array()
        .map_or_else(|| std::slice::from_ref(&db), Vec::as_slice);
    if entries.is_empty() || entries.len() > 10000 {
        return Err(io::Error::other("Expected 1 to 10,000 OSV records"));
    }
    let mut versions = BTreeMap::<(&str, String), BTreeSet<String>>::new();
    let mut skipped = 0;
    if root.join("package-lock.json").try_exists()? {
        let lock = read_json(&root.join("package-lock.json"), 20 * LIMIT)?;
        if !matches!(lock["lockfileVersion"].as_u64(), Some(2 | 3)) {
            return Err(io::Error::other("Expected npm lockfile version 2 or 3"));
        }
        let packages = lock["packages"]
            .as_object()
            .ok_or_else(|| io::Error::other("Missing npm packages"))?;
        for (path, item) in packages {
            if path.is_empty() {
                continue;
            }
            let Some((_, fallback)) = path.rsplit_once("node_modules/") else {
                skipped += 1;
                continue;
            };
            let name = item["name"].as_str().unwrap_or(fallback);
            let Some(version) = item["version"]
                .as_str()
                .filter(|v| safe_label(v) && !v.contains('/'))
            else {
                skipped += 1;
                continue;
            };
            if !safe_label(name) || item["link"] == true {
                skipped += 1;
                continue;
            }
            versions
                .entry(("npm", name.to_owned()))
                .or_default()
                .insert(version.to_owned());
        }
    }
    if root.join("Cargo.lock").try_exists()? {
        for krate in locked::read(&root.join("Cargo.lock"))? {
            if !krate.crates_io() {
                skipped += 1;
                continue;
            }
            versions
                .entry(("crates.io", krate.name))
                .or_default()
                .insert(krate.version);
        }
    }
    if let Some(text) = manifest(root, "requirements.txt")? {
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            if let Some((name, v)) = python_pin(line) {
                versions.entry(("PyPI", name)).or_default().insert(v);
            } else {
                skipped += 1;
            }
        }
    }
    let mut uncovered = versions
        .keys()
        .map(|(eco, _)| *eco)
        .collect::<BTreeSet<_>>();
    let mut report = Review {
        uncovered: Vec::new(),
        packages: versions.values().map(BTreeSet::len).sum(),
        skipped,
        advisories: 0,
        findings: vec![],
    };
    if report.packages == 0 {
        return Err(io::Error::other("No comparable pinned versions"));
    }
    let mut seen = BTreeSet::new();
    let mut comparisons = 0;
    for entry in entries {
        if !entry["withdrawn"].is_null() {
            continue;
        }
        let id = entry["id"]
            .as_str()
            .filter(|id| safe_label(id))
            .ok_or_else(|| io::Error::other("Missing or invalid OSV ID"))?;
        let mut relevant = false;
        for record in entry["affected"]
            .as_array()
            .ok_or_else(|| io::Error::other("Missing OSV affected array"))?
        {
            let Some(ecosystem @ ("npm" | "PyPI" | "crates.io")) =
                record["package"]["ecosystem"].as_str()
            else {
                continue;
            };
            uncovered.remove(ecosystem);
            relevant = true;
            let name = record["package"]["name"]
                .as_str()
                .ok_or_else(|| io::Error::other("Missing OSV package name"))?;
            let Some(locked) = versions.get(&(ecosystem, identity(ecosystem, name))) else {
                continue;
            };
            for version in locked {
                comparisons += 1;
                if comparisons > 100000 {
                    return Err(io::Error::other(
                        "Too many comparisons. Split the advisory file.",
                    ));
                }
                let kind = match affected(record, version) {
                    Some(true) => "affected",
                    None => "review range",
                    Some(false) => continue,
                };
                if seen.insert((id, ecosystem, name, version, kind)) {
                    if report.findings.len() >= 200 {
                        return Err(io::Error::other(
                            "More than 200 findings. Split the advisory file.",
                        ));
                    }
                    report.findings.push(DependencyFinding {
                        kind,
                        name: format!("{name}@{version}"),
                        detail: format!("{ecosystem} · {id}"),
                    });
                }
            }
        }
        report.advisories += usize::from(relevant);
    }
    if report.advisories == 0 {
        return Err(io::Error::other("No active supported advisories in file"));
    }
    report.uncovered = uncovered.into_iter().map(str::to_owned).collect();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_ecosystems_do_not_cross_match() {
        let dir = std::env::temp_dir().join(format!("kw-osv-multi-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("requirements.txt"),
            "Demo_Pkg[extra]==2.0.0\nother>=4\nconditional==1; os_name=='nt'\n",
        )
        .unwrap();
        fs::write(dir.join("Cargo.lock"),"version = 4\n[[package]]\nname = \"demo-pkg\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n[[package]]\nname = \"private\"\nversion = \"1.0.0\"").unwrap();
        let file = dir.join("db.json");
        let mut entry = json!({"id":"TEST-1","affected":[{"package":{"ecosystem":"crates.io","name":"demo-pkg"},"versions":["1.0.0"]},{"package":{"ecosystem":"npm","name":"demo-pkg"},"versions":["1.0.0"]}]});
        fs::write(&file, entry.to_string()).unwrap();
        let r = check(&dir, &file).unwrap();
        assert_eq!((r.packages, r.skipped, r.findings.len()), (2, 3, 1));
        assert_eq!(r.uncovered, ["PyPI"]);
        entry["affected"][1] =
            json!({"package":{"ecosystem":"PyPI","name":"DEMO.pkg"},"versions":["2.0.0"]});
        fs::write(&file, entry.to_string()).unwrap();
        let r = check(&dir, &file).unwrap();
        assert_eq!(r.findings.len(), 2);
        assert!(r.uncovered.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn inclusive_and_exclusive_boundaries_and_unknown_versions() {
        let range = json!({"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.2.3"},{"introduced":"2.0.0"},{"last_affected":"2.0.9"}]});
        for (v, expected) in [
            ("1.2.2", true),
            ("1.2.3", false),
            ("1.2.10", false),
            ("2.0.0", true),
            ("2.0.9", true),
            ("2.0.10", false),
        ] {
            assert_eq!(interval(&range, v), Some(expected));
        }
        assert_eq!(interval(&range, "1.0.0-beta"), None);
        assert_eq!(affected(&json!({"ranges":[{"type":"GIT"}]}), "1.0.0"), None);
    }
    #[test]
    fn nested_versions_aliases_and_withdrawn_records() {
        let dir = std::env::temp_dir().join(format!("kw-osv-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("package-lock.json"),
            json!({"lockfileVersion":3,"packages":{
                "node_modules/pkg":{"version":"2.0.0"},
                "node_modules/lib/node_modules/pkg":{"version":"1.0.0"},
                "node_modules/alias":{"name":"@team/real","version":"2.0.0-beta"},
                "node_modules/linked":{"link":true}
            }})
            .to_string(),
        )
        .unwrap();
        let file = dir.join("db.json");
        let db = json!([{"id":"TEST-1","affected":[{"package":{"name":"pkg","ecosystem":"npm"},"versions":["1.0.0"]},{"package":{"name":"@team/real","ecosystem":"npm"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"}]}]}]},
        {"id":"TEST-2","withdrawn":"2026-01-01","affected":[{"package":{"name":"pkg","ecosystem":"npm"},"versions":["2.0.0"]}]}]);
        fs::write(&file, db.to_string()).unwrap();
        let r = check(&dir, &file).unwrap();
        assert_eq!(
            (r.packages, r.advisories, r.skipped, r.findings.len()),
            (3, 1, 1, 2)
        );
        assert_eq!(r.findings[0].name, "pkg@1.0.0");
        assert_eq!(r.findings[1].kind, "review range");
        fs::write(&file, "[]").unwrap();
        assert!(check(&dir, &file).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
