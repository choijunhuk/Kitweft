//! Read-only inventory of explicitly declared local harness entries.
pub mod github;
pub mod pins;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::Path,
};
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    Skill,
    Agent,
    Mcp,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    pub name: String,
    pub source: &'static str,
    pub version: Option<String>,
    pub conflict: bool,
}
#[derive(Default)]
pub struct Inventory {
    pub entries: Vec<Entry>,
    pub skipped: usize,
    pub limited: bool,
}
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn read(path: &Path) -> io::Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return Ok(None);
    }
    let mut value = String::new();
    fs::File::open(path)?
        .take(256 * 1024 + 1)
        .read_to_string(&mut value)?;
    Ok((value.len() <= 256 * 1024).then_some(value))
}
fn declared_version(text: &str) -> Option<String> {
    text.lines().take(30).find_map(|line| {
        let value = line
            .trim()
            .strip_prefix("version:")
            .or_else(|| line.trim().strip_prefix("version ="))?
            .trim()
            .trim_matches(['\'', '"']);
        (safe(value) && value.len() <= 40).then(|| value.to_owned())
    })
}
fn push(
    out: &mut Inventory,
    kind: Kind,
    name: &str,
    source: &'static str,
    version: Option<String>,
) {
    if !safe(name) {
        out.skipped += 1;
        return;
    }
    if out.entries.len() >= 500 {
        out.limited = true;
        return;
    }
    out.entries.push(Entry {
        kind,
        name: name.into(),
        source,
        version,
        conflict: false,
    });
}
fn scan_dir(out: &mut Inventory, dir: &Path, kind: Kind, source: &'static str) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            out.skipped += 1;
            return Ok(());
        }
    };
    for (index, row) in entries.enumerate() {
        if index >= 600 {
            out.limited = true;
            break;
        }
        let row = match row {
            Ok(row) => row,
            Err(_) => {
                out.skipped += 1;
                continue;
            }
        };
        let path = row.path();
        let name = if kind == Kind::Skill {
            path.file_name().and_then(|n| n.to_str())
        } else {
            path.file_stem().and_then(|n| n.to_str())
        };
        let Some(name) = name else {
            out.skipped += 1;
            continue;
        };
        let file = if kind == Kind::Skill {
            if !row.file_type().is_ok_and(|kind| kind.is_dir()) {
                out.skipped += 1;
                continue;
            }
            path.join("SKILL.md")
        } else {
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("toml" | "md")
            ) {
                continue;
            }
            path.clone()
        };
        match read(&file) {
            Ok(Some(text)) => push(out, kind.clone(), name, source, declared_version(&text)),
            _ => out.skipped += 1,
        }
    }
    Ok(())
}
fn mcp_toml(out: &mut Inventory, file: &Path, source: &'static str) -> io::Result<()> {
    let text = match read(file) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(()),
        Err(_) => {
            out.skipped += 1;
            return Ok(());
        }
    };
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(section) = line
            .strip_prefix("[mcp_servers.")
            .and_then(|s| s.strip_suffix(']'))
        else {
            continue;
        };
        let name = section
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_matches('"');
        if seen.insert(name.to_owned()) {
            push(out, Kind::Mcp, name, source, None);
        }
    }
    Ok(())
}
fn mcp_json(out: &mut Inventory, file: &Path, source: &'static str) -> io::Result<()> {
    let text = match read(file) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(()),
        Err(_) => {
            out.skipped += 1;
            return Ok(());
        }
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        out.skipped += 1;
        return Ok(());
    };
    if let Some(servers) = value.get("mcpServers").and_then(|v| v.as_object()) {
        for (name, item) in servers {
            let version = item
                .get("version")
                .and_then(|v| v.as_str())
                .filter(|v| safe(v) && v.len() <= 40)
                .map(str::to_owned);
            push(out, Kind::Mcp, name, source, version);
        }
    }
    Ok(())
}
pub fn scan(project: &Path, home: &Path) -> io::Result<Inventory> {
    let project = project.canonicalize()?;
    let home = home.canonicalize()?;
    let mut out = Inventory::default();
    for (base, source) in [(&project, "project"), (&home, "user")] {
        if source == "user" && project == home {
            continue;
        }
        for harness in [".codex", ".claude"] {
            let root = base.join(harness);
            scan_dir(&mut out, &root.join("skills"), Kind::Skill, source)?;
            scan_dir(&mut out, &root.join("agents"), Kind::Agent, source)?;
            mcp_toml(&mut out, &root.join("config.toml"), source)?;
        }
        mcp_json(&mut out, &base.join(".mcp.json"), source)?;
    }
    let mut names: BTreeMap<(Kind, String), usize> = BTreeMap::new();
    for entry in &out.entries {
        *names
            .entry((entry.kind.clone(), entry.name.clone()))
            .or_default() += 1;
    }
    for entry in &mut out.entries {
        entry.conflict = names
            .get(&(entry.kind.clone(), entry.name.clone()))
            .is_some_and(|n| *n > 1);
    }
    out.entries
        .sort_by(|a, b| (&a.kind, &a.name, a.source).cmp(&(&b.kind, &b.name, b.source)));
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_versions_only_with_duplicate_conflict() {
        let base = std::env::temp_dir().join(format!("kw-inventory-{}", std::process::id()));
        let project = base.join("project");
        let home = base.join("home");
        fs::create_dir_all(project.join(".codex/skills/build")).unwrap();
        fs::create_dir_all(home.join(".codex/skills/build")).unwrap();
        fs::write(
            project.join(".codex/skills/build/SKILL.md"),
            "---\nversion: 1.2.3\nsecret: hidden\n---",
        )
        .unwrap();
        fs::write(
            home.join(".codex/skills/build/SKILL.md"),
            "---\nversion: 2.0\n---",
        )
        .unwrap();
        fs::write(
            project.join(".mcp.json"),
            r#"{"mcpServers":{"local":{"env":{"TOKEN":"private"},"version":"1.0"}}}"#,
        )
        .unwrap();
        fs::write(project.join(".codex/skills/README.md"), "ordinary file").unwrap();
        fs::write(
            project.join(".codex/config.toml"),
            "[mcp_servers.github]\n[mcp_servers.github.env]\n",
        )
        .unwrap();
        let out = scan(&project, &home).unwrap();
        assert_eq!(out.entries.len(), 4);
        assert_eq!(out.entries.iter().filter(|e| e.conflict).count(), 2);
        assert_eq!(
            out.entries
                .iter()
                .filter(|e| e.kind == Kind::Mcp && e.name == "github")
                .count(),
            1
        );
        let same = scan(&home, &home).unwrap();
        assert_eq!(same.entries.len(), 1);
        assert!(!same.entries[0].conflict);
        assert!(
            out.entries
                .iter()
                .all(|e| e.name != "TOKEN" && e.version.as_deref() != Some("private"))
        );
        fs::remove_dir_all(base).unwrap();
    }
}

/// Kitweft-owned, inert text library. Nothing here is copied into an external harness.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Package {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub role: Option<String>,
    pub source: String,
    pub current: bool,
}
pub struct Library {
    root: std::path::PathBuf,
    folder: std::path::PathBuf,
    project: i64,
}
fn library_name(value: &str) -> bool {
    safe(value) && value != "." && value != ".." && !value.starts_with('.')
}
fn selected_version(file: &Path) -> io::Result<String> {
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 40 {
        return Err(io::Error::other("Invalid selection file"));
    }
    let value = fs::read_to_string(file)?;
    if !library_name(&value) || value.len() > 40 {
        return Err(io::Error::other("Invalid selected version"));
    }
    Ok(value)
}
fn encoded(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}
fn decoded(value: &str) -> Option<String> {
    if !value.len().is_multiple_of(2) || value.len() > 200 || !value.is_ascii() {
        return None;
    }
    let bytes = (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let text = String::from_utf8(bytes).ok()?;
    library_name(&text).then_some(text)
}
fn library_kind(kind: &Kind) -> io::Result<&'static str> {
    match kind {
        Kind::Skill => Ok("skill"),
        Kind::Agent => Ok("agent"),
        Kind::Mcp => Err(io::Error::other(
            "MCP configuration is not an inert text package",
        )),
    }
}
fn selection_lock(dir: &Path) -> io::Result<fs::File> {
    let lock = dir.join(".selection.lock");
    if lock.is_symlink() {
        return Err(io::Error::other("Invalid selection lock"));
    }
    crate::settings_lock(
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock)?,
    )
}
impl Library {
    pub fn local(root: &Path) -> io::Result<Self> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| io::Error::other("No user folder"))?;
        let home = Path::new(&home).canonicalize()?;
        let settings = home.join(".kitweft");
        if settings.is_symlink() {
            return Err(io::Error::other("Kitweft settings folder is a symlink"));
        }
        Self::at(&settings.join("harness-library"), root)
    }
    fn at(folder: &Path, root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::other("Project unavailable"));
        }
        Ok(Self {
            folder: folder.to_owned(),
            project: crate::usage::project_id(&root),
            root,
        })
    }
    fn path(&self, kind: &Kind, name: &str, role: Option<&str>) -> io::Result<std::path::PathBuf> {
        if !library_name(name)
            || role.is_some_and(|r| !library_name(r) || r.eq_ignore_ascii_case("_project"))
        {
            return Err(io::Error::other("Invalid package or role name"));
        }
        let path = self
            .folder
            .join(format!("{:016x}", self.project as u64))
            .join(
                role.map(|value| format!("r-{}", encoded(value)))
                    .unwrap_or_else(|| "_project".into()),
            )
            .join(library_kind(kind)?)
            .join(format!("n-{}", encoded(name)));
        let mut ancestor = Some(path.as_path());
        while let Some(part) = ancestor {
            if part == self.folder.parent().unwrap_or(Path::new("")) {
                break;
            }
            if part
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err(io::Error::other("Library path contains a symlink"));
            }
            ancestor = part.parent();
        }
        Ok(path)
    }
    pub fn install(&self, package: &Package, file: &Path, expected: &str) -> io::Result<()> {
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 128 * 1024 {
            return Err(io::Error::other("Expected small regular text file"));
        }
        let mut data = Vec::new();
        fs::File::open(file)?
            .take(128 * 1024 + 1)
            .read_to_end(&mut data)?;
        if data.len() > 128 * 1024 || data.contains(&0) || std::str::from_utf8(&data).is_err() {
            return Err(io::Error::other("Expected UTF-8 text up to 128 KiB"));
        }
        if data != expected.as_bytes() {
            return Err(io::Error::other("Source changed. Review again"));
        }
        self.store(package, &data)
    }
    fn store(&self, package: &Package, data: &[u8]) -> io::Result<()> {
        let Package {
            kind,
            name,
            version,
            role,
            source,
            ..
        } = package;
        if !library_name(version)
            || version.len() > 40
            || source.trim().is_empty()
            || source.len() > 200
            || source.chars().any(char::is_control)
        {
            return Err(io::Error::other("Invalid version or provenance"));
        }
        let path = self.path(kind, name, role.as_deref())?;
        fs::create_dir_all(&path)?;
        if path.symlink_metadata()?.file_type().is_symlink() {
            return Err(io::Error::other("Library path is a symlink"));
        }
        let _lock = selection_lock(&path)?;
        let version_file = path.join(format!("{}.md", encoded(version)));
        let metadata_file = path.join(format!("{}.json", encoded(version)));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut out = options.open(&version_file)?;
        let mut created_metadata = false;
        let result = (|| -> io::Result<()> {
            use std::io::Write;
            out.write_all(data)?;
            out.sync_all()?;
            let meta = serde_json::json!({"source":source,"version":version});
            let mut info = options.open(&metadata_file)?;
            created_metadata = true;
            info.write_all(meta.to_string().as_bytes())?;
            info.sync_all()?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&version_file);
            if created_metadata {
                let _ = fs::remove_file(&metadata_file);
            }
            return Err(error);
        }
        if let Err(error) = Self::select_locked(&path, version) {
            let _ = fs::remove_file(version_file);
            let _ = fs::remove_file(metadata_file);
            return Err(error);
        }
        Ok(())
    }
    pub fn select(
        &self,
        kind: &Kind,
        name: &str,
        role: Option<&str>,
        version: &str,
    ) -> io::Result<()> {
        let path = self.path(kind, name, role)?;
        let _lock = selection_lock(&path)?;
        Self::select_locked(&path, version)
    }
    fn select_locked(path: &Path, version: &str) -> io::Result<()> {
        if !library_name(version) || version.len() > 40 {
            return Err(io::Error::other("Invalid version"));
        }
        let target = path.join(format!("{}.md", encoded(version)));
        if !target.symlink_metadata()?.is_file() {
            return Err(io::Error::other("Version unavailable"));
        }
        let current = path.join("current");
        if current.is_symlink() {
            return Err(io::Error::other("Selection file is a symlink"));
        }
        let temp = path.join(format!(
            ".current-{}-{}.tmp",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        use std::io::Write;
        let mut output = fs::File::create_new(&temp)?;
        let result = (|| {
            output.write_all(version.as_bytes())?;
            output.sync_all()?;
            drop(output);
            fs::rename(&temp, &current)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
    pub fn remove(
        &self,
        kind: &Kind,
        name: &str,
        role: Option<&str>,
        expected: &str,
    ) -> io::Result<()> {
        let path = self.path(kind, name, role)?;
        let _lock = selection_lock(&path)?;
        let current = path.join("current");
        if selected_version(&current)? != expected {
            return Err(io::Error::other("Selected version changed"));
        }
        fs::remove_file(current)
    }
    pub fn reviewed_text(&self, kind: &Kind, name: &str, role: Option<&str>) -> io::Result<String> {
        let path = self.path(kind, name, role)?;
        let current = selected_version(&path.join("current"))?;
        if !library_name(&current) || current.len() > 40 {
            return Err(io::Error::other("Invalid selected version"));
        }
        read(&path.join(format!("{}.md", encoded(&current))))?
            .ok_or_else(|| io::Error::other("Selected package unavailable"))
    }
    pub fn pinned_text(
        &self,
        kind: &Kind,
        name: &str,
        role: Option<&str>,
        version: &str,
    ) -> io::Result<String> {
        if !library_name(version) || version.len() > 40 {
            return Err(io::Error::other("Invalid version"));
        }
        let path = self.path(kind, name, role)?;
        if selected_version(&path.join("current"))? != version {
            return Err(io::Error::other("Package version changed"));
        }
        let text = read(&path.join(format!("{}.md", encoded(version))))?
            .ok_or_else(|| io::Error::other("Selected package unavailable"))?;
        if selected_version(&path.join("current"))? != version {
            return Err(io::Error::other("Package version changed"));
        }
        Ok(text)
    }
    pub fn search(&self, query: &str) -> io::Result<Vec<Package>> {
        if query.len() > 100 {
            return Err(io::Error::other("Search too long"));
        }
        let base = self.folder.join(format!("{:016x}", self.project as u64));
        let mut found = Vec::new();
        let scopes = match fs::read_dir(base) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
            Err(e) => return Err(e),
        };
        for scope in scopes.take(64).flatten() {
            if !scope.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let scope_name = scope.file_name().to_string_lossy().to_string();
            let role = if scope_name == "_project" {
                None
            } else {
                scope_name.strip_prefix("r-").and_then(decoded)
            };
            if scope_name != "_project" && role.is_none() {
                continue;
            }
            for (dir, kind) in [("skill", Kind::Skill), ("agent", Kind::Agent)] {
                let Ok(entries) = fs::read_dir(scope.path().join(dir)) else {
                    continue;
                };
                for entry in entries.take(256).flatten() {
                    let name = entry
                        .file_name()
                        .to_string_lossy()
                        .strip_prefix("n-")
                        .and_then(decoded)
                        .unwrap_or_default();
                    if !library_name(&name)
                        || !entry.file_type().is_ok_and(|t| t.is_dir())
                        || !name.to_lowercase().contains(&query.to_lowercase())
                    {
                        continue;
                    }
                    let path = entry.path();
                    let current = selected_version(&path.join("current")).ok();
                    let Ok(versions) = fs::read_dir(path) else {
                        continue;
                    };
                    for version_file in versions.take(256).flatten() {
                        if version_file.path().extension().is_none_or(|e| e != "json") {
                            continue;
                        }
                        let version = version_file
                            .path()
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(decoded)
                            .unwrap_or_default();
                        if !library_name(&version) {
                            continue;
                        }
                        let Ok(Some(meta)) = read(&version_file.path()) else {
                            continue;
                        };
                        let Ok(data) = serde_json::from_str::<serde_json::Value>(&meta) else {
                            continue;
                        };
                        let Some(source) = data["source"].as_str() else {
                            continue;
                        };
                        found.push(Package {
                            kind: kind.clone(),
                            name: name.clone(),
                            version: version.clone(),
                            role: role.clone(),
                            source: source.into(),
                            current: current.as_deref() == Some(&version),
                        });
                        if found.len() >= 500 {
                            return Ok(found);
                        }
                    }
                }
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod library_tests {
    use super::*;
    #[test]
    fn failed_install_preserves_existing_metadata() {
        let base = std::env::temp_dir().join(format!(
            "kw-install-conflict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&base).unwrap();
        let lib = Library::at(&base.join("library"), &base).unwrap();
        let dir = lib.path(&Kind::Skill, "review", None).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let previous = dir.join("31.json");
        fs::write(&previous, "existing user data").unwrap();
        let file = base.join("input.md");
        fs::write(&file, "new text").unwrap();
        let item = Package {
            kind: Kind::Skill,
            name: "review".into(),
            role: None,
            version: "1".into(),
            source: "local".into(),
            current: false,
        };
        assert!(lib.install(&item, &file, "new text").is_err());
        let preserved = fs::read_to_string(previous).ok();
        assert!(!dir.join("31.md").exists());
        fs::remove_dir_all(base).unwrap();
        assert_eq!(preserved.as_deref(), Some("existing user data"));
    }
    #[test]
    fn inert_versions_scope_and_rollback() {
        let base = std::env::temp_dir().join(format!(
            "kw-library-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let project = base.join("project");
        fs::create_dir_all(&project).unwrap();
        let file = base.join("input.md");
        let lib = Library::at(&base.join("library"), &project).unwrap();
        fs::write(&file, "version one").unwrap();
        lib.install(
            &Package {
                kind: Kind::Skill,
                name: "review".into(),
                version: "1.0".into(),
                role: Some("Reviewer".into()),
                source: "local reviewed file".into(),
                current: false,
            },
            &file,
            "version one",
        )
        .unwrap();
        fs::write(&file, "version two").unwrap();
        lib.install(
            &Package {
                kind: Kind::Skill,
                name: "review".into(),
                version: "2.0".into(),
                role: Some("Reviewer".into()),
                source: "local reviewed file".into(),
                current: false,
            },
            &file,
            "version two",
        )
        .unwrap();
        assert_eq!(
            lib.reviewed_text(&Kind::Skill, "review", Some("Reviewer"))
                .unwrap(),
            "version two"
        );
        assert!(lib.reviewed_text(&Kind::Skill, "review", None).is_err());
        assert_eq!(lib.search("REV").unwrap().len(), 2);
        lib.select(&Kind::Skill, "review", Some("Reviewer"), "1.0")
            .unwrap();
        assert_eq!(
            lib.reviewed_text(&Kind::Skill, "review", Some("Reviewer"))
                .unwrap(),
            "version one"
        );
        assert!(
            lib.remove(&Kind::Skill, "review", Some("Reviewer"), "2.0")
                .is_err()
        );
        lib.remove(&Kind::Skill, "review", Some("Reviewer"), "1.0")
            .unwrap();
        assert!(
            lib.reviewed_text(&Kind::Skill, "review", Some("Reviewer"))
                .is_err()
        );
        assert!(
            lib.install(
                &Package {
                    kind: Kind::Mcp,
                    name: "server".into(),
                    version: "1.0".into(),
                    role: None,
                    source: "local".into(),
                    current: false
                },
                &file,
                "version two"
            )
            .is_err()
        );
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn case_sensitive_scope_and_fault_tolerant_scan() {
        let base = std::env::temp_dir().join(format!(
            "kw-library-case-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let project = base.join("project");
        let home = base.join("home");
        let file = base.join("input.md");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(home.join(".codex/skills/build")).unwrap();
        fs::write(home.join(".codex/skills/build/SKILL.md"), "version: 1.0").unwrap();
        fs::write(home.join(".codex/config.toml"), [0xff]).unwrap();
        let lib = Library::at(&base.join("library"), &project).unwrap();
        for (name, role, version, text) in [
            ("Review", "Reviewer", "V1", "upper"),
            ("review", "Reviewer", "V1", "lower-name"),
            ("Review", "reviewer", "V1", "lower-role"),
            ("Review", "Reviewer", "v1", "lower-version"),
        ] {
            fs::write(&file, text).unwrap();
            lib.install(
                &Package {
                    kind: Kind::Skill,
                    name: name.into(),
                    version: version.into(),
                    role: Some(role.into()),
                    source: "local".into(),
                    current: false,
                },
                &file,
                text,
            )
            .unwrap();
        }
        assert_eq!(
            lib.pinned_text(&Kind::Skill, "Review", Some("Reviewer"), "v1")
                .unwrap(),
            "lower-version"
        );
        lib.select(&Kind::Skill, "Review", Some("Reviewer"), "V1")
            .unwrap();
        assert_eq!(
            lib.pinned_text(&Kind::Skill, "Review", Some("Reviewer"), "V1")
                .unwrap(),
            "upper"
        );
        assert_eq!(
            lib.pinned_text(&Kind::Skill, "review", Some("Reviewer"), "V1")
                .unwrap(),
            "lower-name"
        );
        assert_eq!(
            lib.pinned_text(&Kind::Skill, "Review", Some("reviewer"), "V1")
                .unwrap(),
            "lower-role"
        );
        assert!(
            lib.pinned_text(&Kind::Skill, "Review", Some("Reviewer"), "v1")
                .is_err()
        );
        assert_eq!(lib.search("review").unwrap().len(), 4);
        let inventory = scan(&project, &home).unwrap();
        assert_eq!(
            inventory
                .entries
                .iter()
                .filter(|e| e.kind == Kind::Skill)
                .count(),
            1
        );
        assert!(inventory.skipped >= 1);
        fs::remove_dir_all(base).unwrap();
    }
}
