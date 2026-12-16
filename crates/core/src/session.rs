//! Store only local filesystem positions. Never persist terminal commands, AI text or file contents.
pub mod history;
use serde_json::json;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub struct ServiceGuard {
    handle: fs::File,
}
impl Drop for ServiceGuard {
    fn drop(&mut self) {
        // A concurrent fork can briefly retain another descriptor for the same open file.
        let _ = self.handle.unlock();
    }
}

impl ServiceGuard {
    pub fn acquire(root: &Path, command: &str) -> io::Result<Self> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| io::Error::other("No user directory"))?;
        let dir = PathBuf::from(home).join(".kitweft/service-locks");
        Self::acquire_at(&dir, root, command)
    }
    pub fn acquire_at(dir: &Path, root: &Path, command: &str) -> io::Result<Self> {
        if command.trim().is_empty() || command.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid service command",
            ));
        }
        let root = root.canonicalize()?;
        fs::create_dir_all(dir)?;
        if dir.symlink_metadata()?.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Service lock folder is a symlink",
            ));
        }
        let hash = |bytes: &[u8]| {
            bytes.iter().fold(0xcbf29ce484222325_u64, |v, b| {
                (v ^ *b as u64).wrapping_mul(0x100000001b3)
            })
        };
        let file = dir.join(format!(
            "{:016x}-{:016x}.lock",
            hash(root.as_os_str().as_encoded_bytes()),
            hash(command.trim().as_bytes())
        ));
        if file.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Service lock is a symlink",
            ));
        }
        let handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(file)?;
        handle.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Service already running in another window",
            ),
            fs::TryLockError::Error(error) => error,
        })?;
        Ok(Self { handle })
    }
}

pub fn state_file() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|p| PathBuf::from(p).join(".kitweft/last-workspace.json"))
}

pub fn bookmark(file: &Path, root: &Path, document: Option<&Path>) -> io::Result<()> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::other("Folder unavailable"));
    }
    let relative = document
        .map(|p| p.strip_prefix(&root).map_err(io::Error::other))
        .transpose()?;
    let relative = relative
        .map(|p| p.to_str().ok_or_else(|| io::Error::other("Non-UTF8 path")))
        .transpose()?;
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Missing state directory"))?;
    fs::create_dir_all(parent)?;
    if parent.is_symlink() || file.is_symlink() {
        return Err(io::Error::other("Invalid bookmark path"));
    }
    let (temp, out) = crate::private_temp(parent)?;
    let result = (|| {
        serde_json::to_writer(
            &out,
            &json!({"root":root.to_str().ok_or_else(||io::Error::other("Non-UTF8 path"))?,"file":relative}),
        )?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn restore(file: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 65536 {
        return None;
    }
    let data: serde_json::Value = serde_json::from_reader(fs::File::open(file).ok()?).ok()?;
    let root = PathBuf::from(data["root"].as_str()?);
    if !root.is_absolute() || !root.is_dir() || root.canonicalize().ok()? != root {
        return None;
    }
    let doc = data["file"].as_str().and_then(|name| {
        let path = Path::new(name);
        if path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let full = root.join(path);
        (full.is_file() && full.canonicalize().ok()? == full).then_some(full)
    });
    Some((root, doc))
}

pub fn profiles(root: &Path) -> Vec<&'static str> {
    let mut commands = Vec::new();
    if root.join("Cargo.toml").is_file() {
        commands.extend(["cargo run", "cargo test"]);
    }
    let npm = root.join("package.json");
    if npm
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() < 1024 * 1024)
        && let Ok(bytes) = fs::read(npm)
        && let Ok(pkg) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        for (key, cmd) in [
            ("dev", "npm run dev"),
            ("start", "npm start"),
            ("test", "npm test"),
            ("build", "npm run build"),
        ] {
            if pkg["scripts"][key].is_string() {
                commands.push(cmd)
            }
        }
    }
    if root.join("manage.py").is_file() {
        commands.push("python3 manage.py runserver")
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bookmark_is_data_only_and_rejects_escapes() {
        let root = std::env::temp_dir().join(format!("kitweft-recent-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let file = root.join("state.json");
        let source = root.join("한글.txt");
        fs::write(&source, "must not be persisted").unwrap();
        bookmark(&file, &root, Some(&source)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let invalid = root.join(std::ffi::OsStr::from_bytes(b"\xff.txt"));
            assert!(bookmark(&file, &root, Some(&invalid)).is_err());
        }
        assert_eq!(restore(&file), Some((root.clone(), Some(source.clone()))));
        assert!(!fs::read_to_string(&file).unwrap().contains("must not"));
        fs::write(&file, json!({"root":root,"file":"../outside"}).to_string()).unwrap();
        assert_eq!(restore(&file), Some((root.clone(), None)));
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"dev":"anything","other":"bad"}}"#,
        )
        .unwrap();
        assert_eq!(profiles(&root), ["npm run dev"]);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod service_guard_tests {
    use super::*;
    #[test]
    fn service_lock_contends_only_for_same_workspace_and_command() {
        let base = std::env::temp_dir().join(format!(
            "kitweft-service-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let a = base.join("a");
        let b = base.join("b");
        let locks = base.join("locks");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let first = ServiceGuard::acquire_at(&locks, &a, " cargo run ").unwrap();
        assert_eq!(
            ServiceGuard::acquire_at(&locks, &a, "cargo run")
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let other_command = ServiceGuard::acquire_at(&locks, &a, "cargo test").unwrap();
        let other_project = ServiceGuard::acquire_at(&locks, &b, "cargo run").unwrap();
        #[cfg(unix)]
        let inherited = first.handle.try_clone().unwrap();
        drop(first);
        let again = ServiceGuard::acquire_at(&locks, &a, "cargo run").unwrap();
        #[cfg(unix)]
        drop(inherited);
        drop((again, other_command, other_project));
        assert!(fs::read_dir(&locks).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("cargo")
        }));
        fs::remove_dir_all(base).unwrap();
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReturnSnapshot {
    pub tool_selection: Option<u64>,
    pub codex_session: Option<String>,
    pub editor_tabs: Option<u8>,
    pub services: Option<u8>,
    pub terminals: Option<u8>,
    pub ai_sessions: Option<u8>,
    pub external_tools: Option<u8>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReturnStatus {
    Available,
    NeedsReview,
    Unavailable,
    NotRecorded,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DomainReturn {
    pub count: Option<u8>,
    pub status: ReturnStatus,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReturnSummary {
    pub tool_selection: Option<u64>,
    pub codex_session: Option<String>,
    pub editor_tabs: DomainReturn,
    pub services: DomainReturn,
    pub terminals: DomainReturn,
    pub ai_sessions: DomainReturn,
    pub external_tools: DomainReturn,
}
pub fn return_file(root: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::other("No user directory"))?;
    let settings = PathBuf::from(home).join(".kitweft");
    if !settings.is_absolute() || settings.is_symlink() {
        return Err(io::Error::other("Invalid return settings directory"));
    }
    Ok(settings.join("return").join(format!(
        "{:016x}.json",
        crate::usage::project_id(&root) as u64
    )))
}
pub(crate) fn valid_session_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// A successful save can still carry a warning about the independent local history.
pub fn remember_return(
    file: &Path,
    root: &Path,
    snapshot: &ReturnSnapshot,
) -> io::Result<Option<String>> {
    let root = root.canonicalize()?;
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Missing return folder"))?;
    fs::create_dir_all(parent)?;
    if parent.symlink_metadata()?.file_type().is_symlink() || file.is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Return path is a symlink",
        ));
    }
    if snapshot
        .codex_session
        .as_deref()
        .is_some_and(|id| !valid_session_id(id) || snapshot.ai_sessions != Some(1))
    {
        return Err(io::Error::other("Invalid saved Codex session"));
    }
    if snapshot.tool_selection.is_some() && snapshot.external_tools != Some(1) {
        return Err(io::Error::other("Invalid saved tool count"));
    }
    let data = json!({"version":1,"project":crate::usage::project_id(&root),"tool_selection":snapshot.tool_selection,"codex_session":snapshot.codex_session,"editor_tabs":snapshot.editor_tabs,"services":snapshot.services,"terminals":snapshot.terminals,"ai_sessions":snapshot.ai_sessions,"external_tools":snapshot.external_tools});
    let (temp, out) = crate::private_temp(parent)?;
    let result = (|| -> io::Result<Option<String>> {
        serde_json::to_writer(&out, &data)?;
        out.sync_all()?;
        drop(out);
        history::save(file, &root, snapshot, || fs::rename(&temp, file))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
fn read_count(data: &serde_json::Value, key: &str) -> io::Result<Option<u8>> {
    if data.get(key).is_none_or(serde_json::Value::is_null) {
        return Ok(None);
    }
    data[key]
        .as_u64()
        .and_then(|v| u8::try_from(v).ok())
        .map(Some)
        .ok_or_else(|| io::Error::other("Invalid return count"))
}
fn review_domain(count: Option<u8>) -> DomainReturn {
    DomainReturn {
        count,
        status: match count {
            None => ReturnStatus::NotRecorded,
            Some(0) => ReturnStatus::Unavailable,
            Some(_) => ReturnStatus::NeedsReview,
        },
    }
}
fn editor_domain(saved: Option<u8>, available: Option<u8>) -> DomainReturn {
    let count = available.filter(|n| *n > 0).or(saved);
    let status = if available.is_some_and(|n| n > 0) {
        ReturnStatus::Available
    } else {
        match saved {
            None => ReturnStatus::NotRecorded,
            Some(_) => ReturnStatus::Unavailable,
        }
    };
    DomainReturn { count, status }
}
fn read_snapshot(file: &Path, root: &Path) -> io::Result<ReturnSnapshot> {
    let root = root.canonicalize()?;
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err(io::Error::other("Invalid return snapshot"));
    }
    let opened = fs::File::open(file)?;
    let opened_meta = opened.metadata()?;
    if !opened_meta.is_file() || opened_meta.len() > 4096 {
        return Err(io::Error::other("Invalid return snapshot"));
    }
    let data: serde_json::Value =
        serde_json::from_reader(opened.take(4097)).map_err(io::Error::other)?;
    if data["version"] != 1 || data["project"] != crate::usage::project_id(&root) {
        return Err(io::Error::other(
            "Return snapshot belongs to another project",
        ));
    }
    let ai_sessions = review_domain(read_count(&data, "ai_sessions")?);
    let codex_session = match &data["codex_session"] {
        serde_json::Value::Null => None,
        serde_json::Value::String(id) if valid_session_id(id) && ai_sessions.count == Some(1) => {
            Some(id.clone())
        }
        _ => return Err(io::Error::other("Invalid saved Codex session")),
    };
    let external_tools = review_domain(read_count(&data, "external_tools")?);
    let tool_selection = match &data["tool_selection"] {
        serde_json::Value::Null => None,
        value if external_tools.count == Some(1) => Some(
            value
                .as_u64()
                .ok_or_else(|| io::Error::other("Invalid tool selection"))?,
        ),
        _ => return Err(io::Error::other("Invalid saved tool count")),
    };
    Ok(ReturnSnapshot {
        tool_selection,
        codex_session,
        editor_tabs: read_count(&data, "editor_tabs")?,
        services: read_count(&data, "services")?,
        terminals: read_count(&data, "terminals")?,
        ai_sessions: ai_sessions.count,
        external_tools: external_tools.count,
    })
}
pub fn read_return(file: &Path, root: &Path) -> io::Result<ReturnSummary> {
    let root = root.canonicalize()?;
    let snapshot = read_snapshot(file, &root)?;
    let available = crate::tab_restore::restore(&root)
        .ok()
        .and_then(|layout| u8::try_from(layout.paths.len()).ok());
    Ok(ReturnSummary {
        tool_selection: snapshot.tool_selection,
        codex_session: snapshot.codex_session,
        editor_tabs: editor_domain(snapshot.editor_tabs, available),
        services: review_domain(snapshot.services),
        terminals: review_domain(snapshot.terminals),
        ai_sessions: review_domain(snapshot.ai_sessions),
        external_tools: review_domain(snapshot.external_tools),
    })
}

pub fn checked_return(
    file: &Path,
    root: &Path,
    expected: &ReturnSummary,
) -> io::Result<ReturnSummary> {
    let current = read_return(file, root)?;
    if &current != expected {
        return Err(io::Error::other(
            "Saved return summary changed. Reload it first.",
        ));
    }
    Ok(current)
}

#[cfg(test)]
mod return_tests {
    use super::*;
    #[test]
    fn summary_keeps_unknown_distinct_from_zero_and_does_not_replay() {
        let base = std::env::temp_dir().join(format!(
            "kitweft-return-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        let other = base.join("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        let file = base.join("state/return.json");
        let mut saved = ReturnSnapshot {
            tool_selection: Some(u64::MAX),
            codex_session: None,
            editor_tabs: Some(1),
            services: Some(2),
            terminals: Some(0),
            ai_sessions: None,
            external_tools: Some(1),
        };
        remember_return(&file, &root, &saved).unwrap();
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains(root.to_str().unwrap()));
        assert!(!raw.contains("command") && !raw.contains("prompt") && !raw.contains("pid"));
        let summary = read_return(&file, &root).unwrap();
        assert_eq!(summary.tool_selection, Some(u64::MAX));
        assert_eq!(summary.editor_tabs.status, ReturnStatus::Unavailable);
        assert_eq!(summary.services.status, ReturnStatus::NeedsReview);
        assert_eq!(summary.terminals.status, ReturnStatus::Unavailable);
        assert_eq!(summary.ai_sessions.status, ReturnStatus::NotRecorded);
        assert!(read_return(&file, &other).is_err());
        let mut old: serde_json::Value = serde_json::from_str(&raw).unwrap();
        old.as_object_mut().unwrap().remove("codex_session");
        old.as_object_mut().unwrap().remove("tool_selection");
        fs::write(&file, old.to_string()).unwrap();
        assert_eq!(read_return(&file, &root).unwrap().codex_session, None);
        saved.codex_session = Some("thread-123".into());
        assert!(remember_return(&file, &root, &saved).is_err());
        saved.ai_sessions = Some(1);
        remember_return(&file, &root, &saved).unwrap();
        assert_eq!(
            read_return(&file, &root).unwrap().codex_session,
            saved.codex_session
        );
        assert!(read_return(&file, &other).is_err());
        for invalid in ["", "../escape", "session\ncommand", &"x".repeat(129)] {
            saved.codex_session = Some(invalid.into());
            assert!(remember_return(&file, &root, &saved).is_err());
            old["ai_sessions"] = json!(1);
            old["codex_session"] = json!(invalid);
            fs::write(&file, old.to_string()).unwrap();
            assert!(read_return(&file, &root).is_err());
        }
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn tab_status_and_count_share_the_same_source() {
        assert_eq!(
            editor_domain(None, Some(2)),
            DomainReturn {
                count: Some(2),
                status: ReturnStatus::Available
            }
        );
        assert_eq!(
            editor_domain(Some(0), Some(2)),
            DomainReturn {
                count: Some(2),
                status: ReturnStatus::Available
            }
        );
        assert_eq!(
            editor_domain(Some(1), None),
            DomainReturn {
                count: Some(1),
                status: ReturnStatus::Unavailable
            }
        );
    }

    #[test]
    fn checked_summary_rejects_changed_removed_and_wrong_project() {
        let base = std::env::temp_dir().join(format!(
            "kitweft-return-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        let other = base.join("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        let file = base.join("return.json");
        let mut snapshot = ReturnSnapshot {
            tool_selection: Some(7),
            codex_session: None,
            editor_tabs: Some(0),
            services: Some(1),
            terminals: Some(0),
            ai_sessions: Some(0),
            external_tools: Some(1),
        };
        remember_return(&file, &root, &snapshot).unwrap();
        let expected = read_return(&file, &root).unwrap();
        assert_eq!(checked_return(&file, &root, &expected).unwrap(), expected);
        assert!(checked_return(&file, &other, &expected).is_err());
        snapshot.tool_selection = Some(8);
        remember_return(&file, &root, &snapshot).unwrap();
        assert!(checked_return(&file, &root, &expected).is_err());
        fs::remove_file(&file).unwrap();
        assert_eq!(
            checked_return(&file, &root, &expected).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::remove_dir_all(base).unwrap();
    }
}
