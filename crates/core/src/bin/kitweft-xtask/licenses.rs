use kitweft_core::environment::locked;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    env, fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
};

fn metadata(root: &Path, local: bool) -> io::Result<Value> {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(root)
        .args(["metadata", "--locked", "--offline", "--format-version", "1"]);
    if local {
        cmd.arg("--no-deps");
    }
    let result = cmd.output()?;
    if !result.status.success() {
        return Err(io::Error::other("Offline Cargo metadata unavailable"));
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}
fn regular(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}
fn declaration(p: &Value) -> Value {
    let license = p["license"].as_str().filter(|s| !s.is_empty());
    let file = p["license_file"].as_str().filter(|s| !s.is_empty());
    let present = file.is_some_and(|f| {
        let base = p["manifest_path"]
            .as_str()
            .and_then(|s| Path::new(s).parent())
            .unwrap_or(Path::new("."));
        regular(&base.join(f))
    });
    json!({"name":p["name"],"version":p["version"],"license":license,"license_file_declared":file.is_some(),"license_file_present":present,"status":if license.is_some()||present{"declared"}else{"review"}})
}
fn graph(data: &Value) -> io::Result<Vec<Value>> {
    let invalid = || io::Error::other("Incomplete Cargo metadata");
    let mut packages = HashMap::new();
    for p in data["packages"].as_array().ok_or_else(invalid)? {
        packages.insert(p["id"].as_str().ok_or_else(invalid)?, p);
    }
    let mut edges = HashMap::new();
    for n in data["resolve"]["nodes"].as_array().ok_or_else(invalid)? {
        edges.insert(
            n["id"].as_str().ok_or_else(invalid)?,
            n["dependencies"].as_array().ok_or_else(invalid)?,
        );
    }
    let mut pending = data["workspace_members"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    while let Some(id) = pending.pop() {
        let key = id.as_str().ok_or_else(invalid)?;
        if seen.insert(key) {
            rows.push(declaration(packages.get(key).ok_or_else(invalid)?));
            pending.extend(edges.get(key).ok_or_else(invalid)?.iter());
        }
    }
    if rows.is_empty() {
        return Err(invalid());
    }
    Ok(rows)
}

// shortcut: accept simple normalized Cargo package fields only. Unknown formats require manual review.
fn cached(path: &Path, p: &locked::Package) -> Option<Value> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let mut fields = json!({"manifest_path":path});
    for line in text
        .lines()
        .map(str::trim)
        .skip_while(|s| *s != "[package]")
        .skip(1)
        .take_while(|s| !s.starts_with('['))
    {
        if let Some((k, v)) = line.split_once('=')
            && matches!(k.trim(), "name" | "version" | "license" | "license-file")
        {
            fields[k.trim().replace('-', "_")] =
                json!(serde_json::from_str::<String>(v.trim()).ok()?);
        }
    }
    (fields["name"] == p.name && fields["version"] == p.version).then(|| declaration(&fields))
}
fn fallback(root: &Path, registry: &Path, local: &Value) -> io::Result<Vec<Value>> {
    let packages = local["packages"]
        .as_array()
        .ok_or_else(|| io::Error::other("No workspace packages"))?;
    let sources = fs::read_dir(registry)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("index.crates.io-")
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    Ok(locked::read(&root.join("Cargo.lock"))?.into_iter().map(|p|{
        let found=if p.source.is_none(){
            packages.iter().find(|m|m["name"]==p.name && m["version"]==p.version).map(declaration)
        }else if p.crates_io(){
            sources.iter().find_map(|dir|cached(&dir.join(format!("{}-{}/Cargo.toml",p.name,p.version)),&p))
        }else{None};
        found.unwrap_or_else(||json!({"name":p.name,"version":p.version,"license":null,"license_file_declared":false,"license_file_present":false,"status":"unresolved"}))
    }).collect())
}
fn asset(root: &Path, relative: &Path) -> Option<Value> {
    let ext = relative.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "png"
            | "gif"
            | "jpg"
            | "jpeg"
            | "svg"
            | "webp"
            | "ico"
            | "icns"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
    ) || relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let file = root.join(relative);
    let display = relative.to_string_lossy();
    if file.is_symlink() {
        return Some(
            json!({"path":display,"license_file":null,"status":"review","reason":"symlink"}),
        );
    }
    if !regular(&file) {
        return None;
    }
    let mut suffixed = relative.as_os_str().to_os_string();
    suffixed.push(".LICENSE");
    let license = [
        PathBuf::from(suffixed),
        relative.with_extension("LICENSE"),
        relative.with_file_name("LICENSE"),
        relative.with_file_name("COPYING"),
    ]
    .into_iter()
    .find(|p| regular(&root.join(p)));
    Some(
        json!({"path":display,"license_file":license.as_ref().map(|p|p.to_string_lossy()),"status":if license.is_some(){"file-present"}else{"review"}}),
    )
}
pub fn run() -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let (scope, mut deps) = match metadata(root, false) {
        Ok(data) => ("offline resolved dependency graph", graph(&data)?),
        Err(_) => {
            let home = env::var_os("CARGO_HOME")
                .map(PathBuf::from)
                .or_else(|| env::home_dir().map(|h| h.join(".cargo")))
                .ok_or_else(|| io::Error::other("No Cargo home"))?;
            (
                "offline Cargo.lock all targets; missing cache entries unresolved",
                fallback(root, &home.join("registry/src"), &metadata(root, true)?)?,
            )
        }
    };
    let tracked = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z"])
        .output()?;
    if !tracked.status.success() {
        return Err(io::Error::other("Cannot list tracked assets"));
    }
    let mut assets = Vec::new();
    for bytes in tracked.stdout.split(|b| *b == 0) {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            Path::new(std::ffi::OsStr::from_bytes(bytes))
        };
        #[cfg(not(unix))]
        let path = Path::new(std::str::from_utf8(bytes).map_err(io::Error::other)?);
        if let Some(row) = asset(root, path) {
            assets.push(row);
        }
    }
    deps.sort_by(|a, b| {
        a["name"]
            .as_str()
            .cmp(&b["name"].as_str())
            .then(a["version"].as_str().cmp(&b["version"].as_str()))
    });
    assets.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let report = json!({"schema":1,"scope":scope,"dependencies":deps,"assets":assets,"review":{"dependencies":deps.iter().filter(|d|d["status"]!="declared").count(),"assets":assets.iter().filter(|a|a["status"]!="file-present").count()}});
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_cache_and_unreachable_packages_are_distinguished() {
        let root = env::temp_dir().join(format!(
            "kw-lic-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("Cargo.lock"),"version = 4\n[[package]]\nname = \"app\"\nversion = \"1\"\n[[package]]\nname = \"missing\"\nversion = \"2\"\nsource = \"registry+https://example.invalid\"\n").unwrap();
        fs::write(root.join("LICENSE"), "fixture").unwrap();
        let meta = json!({"workspace_members":["a"],"packages":[{"id":"a","name":"app","version":"1","manifest_path":root.join("Cargo.toml"),"license_file":"LICENSE"},{"id":"u","name":"unused","version":"2"}],"resolve":{"nodes":[{"id":"a","dependencies":[]},{"id":"u","dependencies":[]}]}});
        let rows = graph(&meta).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["status"], "declared");
        let all = fallback(&root, &root.join("none"), &meta).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1]["status"], "unresolved");
        fs::write(root.join("logo.svg"), "example").unwrap();
        fs::write(root.join("demo.gif"), b"GIF89a").unwrap();
        assert!(asset(&root, Path::new("demo.gif")).is_some());
        fs::write(root.join("logo.LICENSE"), "specific").unwrap();
        assert_eq!(
            asset(&root, Path::new("logo.svg")).unwrap()["license_file"],
            "logo.LICENSE"
        );
        assert!(asset(&root, Path::new("../outside.svg")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("logo.svg", root.join("linked.svg")).unwrap();
            assert_eq!(
                asset(&root, Path::new("linked.svg")).unwrap()["reason"],
                "symlink"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}
