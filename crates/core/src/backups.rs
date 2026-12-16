//! Local snapshots of Kitweft's data-only settings files.
mod git_sync;
pub mod webdav;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const FILES: [&str; 3] = ["groups.json", "last-workspace.json", "projects.json"];
const MAX_FILE: u64 = 1024 * 1024;
const MAX_PROJECTS: u64 = 4 * MAX_FILE;
const MAX_SNAPSHOT: u64 = MAX_PROJECTS + 2 * MAX_FILE + 4096;
const MAX_BACKUPS: usize = 25;
static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub created_ms: u128,
    pub files: usize,
}
#[derive(Clone)]
pub struct Preview {
    pub file: String,
    pub before: String,
    pub after: String,
    pub differences: Vec<String>,
    snapshot_id: String,
    destination: PathBuf,
    current: Option<Vec<u8>>,
    candidate: Vec<u8>,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preview")
            .field("file", &self.file)
            .field("snapshot_id", &self.snapshot_id)
            .finish_non_exhaustive()
    }
}

fn data_file(name: &str) -> bool {
    let Some((category, leaf)) = name.split_once('/') else {
        return false;
    };
    matches!(category, "memory" | "workflows" | "return")
        && leaf.ends_with(".json")
        && leaf.len() <= 80
        && leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn allowed(name: &str) -> bool {
    FILES.contains(&name) || data_file(name)
}
fn settings_file(settings: &Path, name: &str) -> io::Result<PathBuf> {
    if !allowed(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported settings file",
        ));
    }
    let path = settings.join(name);
    if data_file(name) {
        let parent = path.parent().unwrap();
        if parent.is_symlink() {
            return Err(io::Error::other("Backup category is a symlink"));
        }
    }
    Ok(path)
}
fn safe_regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_file() && info.len() <= file_limit(path) => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "settings entry must be a small regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
fn file_limit(path: &Path) -> u64 {
    if path.file_name().is_some_and(|name| name == "projects.json") {
        MAX_PROJECTS
    } else {
        MAX_FILE
    }
}
fn validated(name: &str, bytes: &[u8]) -> io::Result<Value> {
    let value: Value = serde_json::from_slice(bytes)?;
    if data_file(name) && crate::memory::sensitive(&value.to_string()) {
        return Err(io::Error::other("Possible credential in private data"));
    }
    if bytes.len() as u64
        > if name == "projects.json" {
            MAX_PROJECTS
        } else {
            MAX_FILE
        }
    {
        return Err(io::Error::other("settings payload too large"));
    }
    match name {
        _ if data_file(name) => {
            if name.starts_with("memory/") {
                let rows = value
                    .as_array()
                    .ok_or_else(|| io::Error::other("Invalid memory rows"))?;
                if rows.len() > 1024
                    || rows.iter().any(|row| {
                        !row.is_object()
                            || ["title", "summary", "source", "scope"]
                                .iter()
                                .any(|key| row[*key].as_str().is_none_or(|text| text.len() > 8192))
                    })
                {
                    return Err(io::Error::other("Invalid memory rows"));
                }
            } else if name.starts_with("workflows/") {
                crate::workflow::Plan::parse(&serde_json::to_string(&value)?)
                    .map_err(io::Error::other)?;
            } else if !value.is_object() {
                return Err(io::Error::other("Invalid return summary"));
            }
        }
        "groups.json" => {
            let groups: BTreeMap<String, String> = serde_json::from_value(value.clone())?;
            if groups.len() > 10_000
                || groups.iter().any(|(key, label)| {
                    key.len() > 4096 || label.len() > 256 || label.chars().any(char::is_control)
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid project groups",
                ));
            }
        }
        "last-workspace.json" => {
            let object = value.as_object().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid workspace bookmark")
            })?;
            if object.keys().any(|key| key != "root" && key != "file")
                || !object.get("root").is_some_and(Value::is_string)
                || !object
                    .get("file")
                    .is_some_and(|entry| entry.is_null() || entry.is_string())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid workspace bookmark",
                ));
            }
            let root = Path::new(object["root"].as_str().unwrap());
            if !root.is_absolute()
                || object["root"]
                    .as_str()
                    .is_some_and(|text| text.len() > 4096)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid workspace path",
                ));
            }
            if let Some(file) = object["file"].as_str() {
                let relative = Path::new(file);
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|part| !matches!(part, std::path::Component::Normal(_)))
                    || file.len() > 4096
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid bookmark file",
                    ));
                }
            }
        }
        "projects.json" => {
            let entries = value
                .as_object()
                .ok_or_else(|| io::Error::other("invalid project metadata"))?;
            if entries.len() > 10_000
                || entries.iter().any(|(path, entry)| {
                    path.len() > 4096 || !Path::new(path).is_absolute() || !entry.is_object()
                })
            {
                return Err(io::Error::other("invalid project metadata"));
            }
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported settings file",
            ));
        }
    }
    Ok(value)
}
fn read(settings: &Path, name: &str) -> io::Result<Option<Value>> {
    let Some(bytes) = raw(settings, name)? else {
        return Ok(None);
    };
    Ok(Some(validated(name, &bytes)?))
}
fn raw(settings: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let path = settings_file(settings, name)?;
    if !safe_regular(&path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take(file_limit(&path) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > file_limit(&settings_file(settings, name)?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "settings file too large",
        ));
    }
    Ok(Some(bytes))
}
// shortcut: FNV64 detects accidental corruption, not malicious forgery; add an authenticated digest when importing backups from untrusted sources.
fn fingerprint(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
fn serialized(value: &Value) -> io::Result<Vec<u8>> {
    Ok(serde_json::to_vec(value)?)
}
fn unique() -> io::Result<String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    Ok(format!(
        "b{nanos}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
fn backup_dir(settings: &Path) -> io::Result<PathBuf> {
    if settings
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "settings directory is a symlink",
        ));
    }
    fs::create_dir_all(settings)?;
    let dir = settings.join("backups");
    if dir
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "backup directory is a symlink",
        ));
    }
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
fn imported_dir(settings: &Path) -> io::Result<PathBuf> {
    backup_dir(settings)?;
    let dir = settings.join("imported-backups");
    if dir
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "imported backup directory is a symlink",
        ));
    }
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
fn snapshot_path(settings: &Path, id: &str) -> io::Result<PathBuf> {
    snapshot_in(&settings.join("backups"), id)
}
fn snapshot_in(directory: &Path, id: &str) -> io::Result<PathBuf> {
    if id.len() > 64
        || !id.starts_with('b')
        || !id
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || letter == '-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid backup id",
        ));
    }
    Ok(directory.join(format!("{id}.json")))
}
fn load(settings: &Path, id: &str) -> io::Result<Value> {
    let local = snapshot_path(settings, id)?;
    if local.symlink_metadata().is_ok() {
        load_at(&settings.join("backups"), id)
    } else {
        load_at(&settings.join("imported-backups"), id)
    }
}
fn load_at(directory: &Path, id: &str) -> io::Result<Value> {
    let raw = read_snapshot(directory, id)?;
    decode(&raw, id)
}
fn shareable_at(directory: &Path, id: &str) -> io::Result<bool> {
    shareable_bytes(&read_snapshot(directory, id)?, id)
}

fn shareable_bytes(raw: &[u8], id: &str) -> io::Result<bool> {
    let payload = decode(raw, id)?;
    let envelope: Value = serde_json::from_slice(raw)?;
    if envelope["created_ms"].as_u64().is_none()
        || envelope["shareable"] != true
        || envelope.as_object().is_none_or(|fields| fields.len() != 6)
    {
        return Ok(false);
    }
    let files = payload.as_object().unwrap();
    if files.is_empty()
        || files.iter().any(|(name, value)| {
            !matches!(name.as_str(), "groups.json" | "last-workspace.json")
                || value.as_object().is_none_or(|entries| {
                    entries.iter().any(|(key, v)| {
                        crate::memory::sensitive(key)
                            || v.as_str().is_some_and(crate::memory::sensitive)
                    })
                })
        })
    {
        return Ok(false);
    }
    // Round-trip the actual field order to catch duplicate keys without relying on feature unification.
    Ok(serialized(&envelope)? == raw)
}

fn require_shared(raw: &[u8], id: &str) -> io::Result<()> {
    if !shareable_bytes(raw, id)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Only explicitly shareable settings snapshots may be exchanged",
        ));
    }
    Ok(())
}
fn read_snapshot(directory: &Path, id: &str) -> io::Result<Vec<u8>> {
    let path = snapshot_in(directory, id)?;
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_file() || meta.len() > MAX_SNAPSHOT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid snapshot",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid snapshot",
        ));
    }
    let mut raw = Vec::new();
    file.take(MAX_SNAPSHOT + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_SNAPSHOT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot too large",
        ));
    }
    Ok(raw)
}
fn decode(raw: &[u8], id: &str) -> io::Result<Value> {
    let envelope: Value = serde_json::from_slice(raw)?;
    if envelope["version"] != 1 || envelope["id"] != id {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported snapshot",
        ));
    }
    let payload = &envelope["payload"];
    let files = payload
        .as_object()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid payload"))?;
    if files.keys().any(|name| !allowed(name)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected backup file",
        ));
    }
    if fingerprint(&serialized(payload)?) != envelope["checksum"].as_str().unwrap_or_default() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backup checksum mismatch",
        ));
    }
    for (name, value) in files {
        validated(name, &serialized(value)?)?;
    }
    Ok(payload.clone())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Exchange {
    pub exported: usize,
    pub imported: usize,
    pub skipped: usize,
}

fn checked_exchange(folder: &Path) -> io::Result<PathBuf> {
    if !folder.is_absolute() || !fs::symlink_metadata(folder)?.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choose an existing absolute folder without a symlink",
        ));
    }
    folder.canonicalize()
}
fn ids(directory: &Path, strict: bool) -> io::Result<(Vec<String>, usize)> {
    let mut found = Vec::new();
    let mut skipped = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if snapshot_in(directory, id).is_err() {
            continue;
        }
        let mut parts = id.strip_prefix('b').unwrap_or_default().split('-');
        if !parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            || !parts.next().is_some_and(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            continue;
        }
        if let Err(error) = load_at(directory, id) {
            if strict {
                return Err(io::Error::new(
                    error.kind(),
                    format!("Invalid exchange snapshot {id}: {error}"),
                ));
            }
            skipped += 1;
            continue;
        }
        found.push(id.to_owned());
        if found.len() > 10_000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many snapshots in exchange folder",
            ));
        }
    }
    Ok((found, skipped))
}
fn copy_new(from: &Path, to: &Path, id: &str) -> io::Result<bool> {
    let input = read_snapshot(from, id)?;
    require_shared(&input, id)?;
    save_shared(to, id, &input)
}
fn import_shared(settings: &Path, id: &str, bytes: &[u8]) -> io::Result<String> {
    require_shared(bytes, id)?;
    let local = backup_dir(settings)?;
    let local_file = snapshot_in(&local, id)?;
    if local_file.try_exists()? {
        if read_snapshot(&local, id)? != bytes {
            return Err(io::Error::other("Local snapshot ID conflict"));
        }
        return Ok("Identical local snapshot already exists".into());
    }
    let imported = imported_dir(settings)?;
    let added = save_shared(&imported, id, bytes)?;
    Ok(if added {
        format!("Imported {} · review before restoring", id)
    } else {
        "Identical import already exists".into()
    })
}
fn save_shared(to: &Path, id: &str, input: &[u8]) -> io::Result<bool> {
    let destination = snapshot_in(to, id)?;
    match write_private(&destination, input) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if read_snapshot(to, id)? == input {
                Ok(false)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "snapshot ID has different contents",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

/// Exchange only validated settings snapshots with a folder chosen by the user.
pub fn exchange(settings: &Path, selected_folder: &Path) -> io::Result<Exchange> {
    let local = backup_dir(settings)?;
    let imported = imported_dir(settings)?;
    let other = checked_exchange(selected_folder)?;
    if local == other || imported == other {
        return Ok(Exchange {
            exported: 0,
            imported: 0,
            skipped: 0,
        });
    }
    let (local_ids, local_skipped) = ids(&local, false)?;
    let (imported_ids, imported_skipped) = ids(&imported, false)?;
    let (mut other_ids, _) = ids(&other, true)?;
    let mut owned: BTreeMap<String, &Path> = BTreeMap::new();
    for (directory, ids) in [(&local, local_ids), (&imported, imported_ids)] {
        for id in ids {
            if load_at(directory, &id)?.get("projects.json").is_some()
                || !shareable_at(directory, &id)?
            {
                continue;
            }
            if let Some(previous) = owned.get(&id) {
                if read_snapshot(previous, &id)? != read_snapshot(directory, &id)? {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "local snapshot ID has different contents",
                    ));
                }
            } else {
                owned.insert(id, directory.as_path());
            }
        }
    }
    for id in other_ids.iter().filter(|id| owned.contains_key(*id)) {
        if read_snapshot(owned[id], id)? != read_snapshot(&other, id)? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "snapshot ID has different contents",
            ));
        }
    }
    let mut counts = Exchange {
        exported: 0,
        imported: 0,
        skipped: local_skipped + imported_skipped,
    };
    for (id, directory) in &owned {
        counts.exported += usize::from(copy_new(directory, &other, id)?);
    }
    // Keep the remote folder as the archive. Only recent validated snapshots enter the local imported cache.
    other_ids.retain(|id| {
        load_at(&other, id).is_ok_and(|payload| payload.get("projects.json").is_none())
            && shareable_at(&other, id).unwrap_or(false)
    });
    other_ids.sort_by(|a, b| b.cmp(a));
    other_ids.truncate(MAX_BACKUPS);
    for id in other_ids {
        if !owned.contains_key(&id) {
            counts.imported += usize::from(copy_new(&other, &imported, &id)?);
        }
    }
    for old in list_at(&imported)?.into_iter().skip(MAX_BACKUPS) {
        fs::remove_file(imported.join(format!("{}.json", old.id)))?;
    }
    Ok(counts)
}
pub fn create(settings: &Path) -> io::Result<Snapshot> {
    create_with(settings, true, &FILES, false).map(|(snapshot, _)| snapshot)
}
pub fn create_shareable(settings: &Path) -> io::Result<Snapshot> {
    create_with(settings, false, &FILES, false).map(|(snapshot, _)| snapshot)
}
pub fn create_selected(settings: &Path, names: &[&str]) -> io::Result<(Snapshot, bool)> {
    if names.is_empty()
        || names.iter().any(|name| !allowed(name))
        || names
            .iter()
            .enumerate()
            .any(|(i, name)| names[..i].contains(name))
    {
        return Err(io::Error::other("Select unique supported settings files"));
    }
    create_with(settings, true, names, true)
}
fn create_with(
    settings: &Path,
    private: bool,
    names: &[&str],
    dedupe: bool,
) -> io::Result<(Snapshot, bool)> {
    let mut files = serde_json::Map::new();
    for &name in names {
        if (name == "projects.json" || data_file(name)) && !private {
            continue;
        }
        if let Some(value) = read(settings, name)? {
            files.insert(name.into(), value);
        }
    }
    if files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no app settings to back up",
        ));
    }
    let dir = backup_dir(settings)?;
    let mut payload = Value::Object(files);
    if !private {
        payload.sort_all_objects();
    }
    if dedupe {
        let latest = list_at(&dir)?.into_iter().find(|saved| {
            load_at(&dir, &saved.id).is_ok_and(|old| {
                old.as_object().map(|map| map.keys().collect::<Vec<_>>())
                    == payload
                        .as_object()
                        .map(|map| map.keys().collect::<Vec<_>>())
            }) && !shareable_at(&dir, &saved.id).unwrap_or(true)
        });
        if let Some(saved) = latest
            && load_at(&dir, &saved.id).is_ok_and(|old| old == payload)
        {
            return Ok((saved, true));
        }
    }
    let id = unique()?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let keys = payload
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let mut envelope = json!({"version":1,"id":id,"payload":payload,"checksum":fingerprint(&serialized(&payload)?),"created_ms":time,"shareable":!private});
    if !private {
        envelope.sort_all_objects();
    }
    let target = snapshot_path(settings, &id)?;
    let bytes = serialized(&envelope)?;
    if !private {
        require_shared(&bytes, &id)?;
    }
    write_private(&target, &bytes)?;
    // Retention applies only to recognized snapshot names. The newest snapshot is already durable.
    for old in list_at(&dir)?
        .into_iter()
        .filter(|old| {
            old.id != id
                && load_at(&dir, &old.id).is_ok_and(|payload| {
                    payload
                        .as_object()
                        .is_some_and(|map| map.keys().cloned().collect::<Vec<_>>() == keys)
                })
        })
        .skip(MAX_BACKUPS - 1)
    {
        fs::remove_file(dir.join(format!("{}.json", old.id)))?;
    }
    Ok((
        Snapshot {
            id,
            created_ms: time,
            files: payload.as_object().unwrap().len(),
        },
        false,
    ))
}
pub fn list(settings: &Path) -> io::Result<Vec<Snapshot>> {
    let dir = backup_dir(settings)?;
    let imported = imported_dir(settings)?;
    let mut result = list_at(&dir)?;
    for snapshot in list_at(&imported)? {
        if !result.iter().any(|item| item.id == snapshot.id) {
            result.push(snapshot);
        }
    }
    result.sort_by(|left, right| {
        right
            .created_ms
            .cmp(&left.created_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok(result)
}
fn list_at(dir: &Path) -> io::Result<Vec<Snapshot>> {
    let mut result = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if snapshot_in(dir, id).is_err() {
            continue;
        }
        let valid = match load_at(dir, id) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let created_ms: u128 = id
            .strip_prefix('b')
            .and_then(|s| s.split('-').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        result.push(Snapshot {
            id: id.into(),
            created_ms: created_ms / 1_000_000,
            files: valid.as_object().unwrap().len(),
        });
    }
    result.sort_by(|left, right| {
        right
            .created_ms
            .cmp(&left.created_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok(result)
}
fn describe(name: &str, value: Option<&Value>) -> String {
    match (name, value) {
        (_, None) => "Absent".into(),
        ("groups.json", Some(value)) => format!(
            "{} groups",
            value.as_object().map_or(0, |groups| groups.len())
        ),
        ("projects.json", Some(value)) => format!(
            "{} project records",
            value.as_object().map_or(0, |items| items.len())
        ),
        (_, Some(value)) if data_file(name) => {
            format!("{} data items", value.as_array().map_or(1, Vec::len))
        }
        (_, Some(_)) => "Workspace bookmark present".into(),
    }
}
fn differences(name: &str, before: Option<&Value>, after: &Value) -> Vec<String> {
    if before == Some(after) {
        return vec!["No content changes".into()];
    }
    if !matches!(name, "groups.json" | "last-workspace.json") {
        return vec!["Private content differs · details hidden".into()];
    }
    let empty = serde_json::Map::new();
    let old = before.and_then(Value::as_object).unwrap_or(&empty);
    let new = after.as_object().unwrap_or(&empty);
    let display = |text: &str| {
        if crate::memory::sensitive(text) {
            return "[redacted]".to_owned();
        }
        let mut safe = String::with_capacity(text.len());
        for c in text.chars() {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                safe.extend(c.escape_default());
            } else {
                safe.push(c);
            }
        }
        safe
    };
    let rendered = |value: &Value| value.as_str().map(display).unwrap_or_else(|| "∅".into());
    let keys = old
        .keys()
        .chain(new.keys())
        .collect::<std::collections::BTreeSet<_>>();
    keys.into_iter()
        .filter_map(|key| {
            if old.get(key) == new.get(key) {
                return None;
            }
            let label = display(key);
            match (old.get(key), new.get(key)) {
                (Some(a), Some(b)) => {
                    Some(format!("~ {label} · {} → {}", rendered(a), rendered(b)))
                }
                (Some(a), None) => Some(format!("− {label} · {}", rendered(a))),
                (None, Some(b)) => Some(format!("+ {label} · {}", rendered(b))),
                _ => None,
            }
        })
        .collect()
}

pub fn preview(settings: &Path, id: &str, name: &str) -> io::Result<Preview> {
    let destination = settings_file(settings, name)?;
    let saved = load(settings, id)?;
    let Some(after) = saved.get(name) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "file absent from backup",
        ));
    };
    let current = raw(settings, name)?;
    let before = current
        .as_deref()
        .and_then(|bytes| validated(name, bytes).ok());
    Ok(Preview {
        file: name.to_owned(),
        before: if current.is_some() && before.is_none() {
            "Invalid local settings".into()
        } else {
            describe(name, before.as_ref())
        },
        after: describe(name, Some(after)),
        differences: differences(name, before.as_ref(), after),
        snapshot_id: id.to_owned(),
        destination,
        current,
        candidate: serialized(after)?,
    })
}
#[cfg(windows)]
fn replace_file(destination: &Path, replacement: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let destination = wide(destination);
    let replacement = wide(replacement);
    if unsafe {
        ReplaceFileW(
            destination.as_ptr(),
            replacement.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(not(windows))]
fn replace_file(destination: &Path, replacement: &Path) -> io::Result<()> {
    fs::rename(replacement, destination)
}
pub fn restore(settings: &Path, id: &str, preview: &Preview) -> io::Result<Option<PathBuf>> {
    let path = settings_file(settings, &preview.file)?;
    let payload = load(settings, id)?;
    let after = payload
        .get(&preview.file)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "file absent from backup"))?;
    let before = raw(settings, &preview.file)?;
    if id != preview.snapshot_id
        || path != preview.destination
        || serialized(after)? != preview.candidate
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "backup or target changed since preview",
        ));
    }
    if before != preview.current {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "settings changed since preview",
        ));
    }
    let bytes = &preview.candidate;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        if parent.is_symlink() {
            return Err(io::Error::other("Backup category is a symlink"));
        }
    }
    let temp = path.with_extension(format!("restore-{}.tmp", unique()?));
    write_private(&temp, bytes)?;
    let recovery_result = before
        .as_ref()
        .map(|previous| {
            let path = backup_dir(settings)?.join(format!("recovery-{}.bin", unique()?));
            write_private(&path, previous)?;
            Ok::<_, io::Error>(path)
        })
        .transpose();
    let recovery = match recovery_result {
        Ok(recovery) => recovery,
        Err(error) => {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
    };
    let outcome = (|| {
        if raw(settings, &preview.file)? != preview.current {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "settings changed during restore",
            ));
        }
        if before.is_some() {
            replace_file(&path, &temp)
        } else {
            fs::hard_link(&temp, &path)?;
            fs::remove_file(&temp)
        }
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(temp);
    }
    outcome.map(|()| recovery)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local_project(value: &str) -> String {
        if cfg!(windows) {
            value.replace("/project", "C:/project")
        } else {
            value.into()
        }
    }
    #[test]
    fn selected_snapshot_reuses_identical_payload_and_preserves_private_data() {
        let settings =
            std::env::temp_dir().join(format!("kitweft-select-backup-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), "{}").unwrap();
        fs::write(
            settings.join("projects.json"),
            local_project(r#"{"/project":{"note":"private"}}"#),
        )
        .unwrap();
        let (first, reused) = create_selected(&settings, &["projects.json"]).unwrap();
        assert!(!reused && first.files == 1);
        let (same, reused) = create_selected(&settings, &["projects.json"]).unwrap();
        assert!(reused && same.id == first.id);
        assert!(create_selected(&settings, &["projects.json", "projects.json"]).is_err());
        assert!(create_selected(&settings, &["secret.env"]).is_err());
        fs::write(
            settings.join("projects.json"),
            local_project(r#"{"/project":{"note":"changed"}}"#),
        )
        .unwrap();
        let (next, reused) = create_selected(&settings, &["projects.json"]).unwrap();
        assert!(!reused && next.id != first.id);
        fs::write(
            settings.join("projects.json"),
            local_project(r#"{"/project":{"note":"private"}}"#),
        )
        .unwrap();
        let (returned, reused) = create_selected(&settings, &["projects.json"]).unwrap();
        assert!(!reused && returned.id != first.id);
        assert_eq!(
            preview(&settings, &first.id, "projects.json")
                .unwrap()
                .after,
            "1 project records"
        );
        let shared = settings.join("shared");
        fs::create_dir(&shared).unwrap();
        let group = create_selected(&settings, &["groups.json"]).unwrap().0;
        assert_eq!(exchange(&settings, &shared).unwrap().exported, 0);
        for n in 0..MAX_BACKUPS {
            fs::write(
                settings.join("projects.json"),
                local_project(&format!(r#"{{"/project":{{"note":"{n}"}}}}"#)),
            )
            .unwrap();
            create_selected(&settings, &["projects.json"]).unwrap();
        }
        assert!(snapshot_path(&settings, &group.id).unwrap().is_file());
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn private_notes_restore_locally_but_never_export_by_default() {
        let base =
            std::env::temp_dir().join(format!("kitweft-private-backup-{}", std::process::id()));
        let settings = base.join("settings");
        let shared = base.join("shared");
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir(&shared).unwrap();
        fs::write(settings.join("groups.json"), "{}").unwrap();
        fs::write(
            settings.join("projects.json"),
            local_project(r#"{"/project":{"note":"private text"}}"#),
        )
        .unwrap();
        let local = create(&settings).unwrap();
        assert_eq!(local.files, 2);
        assert_eq!(
            preview(&settings, &local.id, "projects.json")
                .unwrap()
                .after,
            "1 project records"
        );
        assert_eq!(exchange(&settings, &shared).unwrap().exported, 0);
        fs::write(shared.join("bookmarks.json"), "{}").unwrap();
        let public = create_shareable(&settings).unwrap();
        assert_eq!(exchange(&settings, &shared).unwrap().exported, 1);
        let exported = fs::read_to_string(shared.join(format!("{}.json", public.id))).unwrap();
        assert!(!exported.contains("private text") && !exported.contains("projects.json"));
        for _ in 0..MAX_BACKUPS {
            create_shareable(&settings).unwrap();
        }
        assert!(snapshot_path(&settings, &local.id).unwrap().is_file());
        fs::write(settings.join("projects.json"), "{}").unwrap();
        let view = preview(&settings, &local.id, "projects.json").unwrap();
        restore(&settings, &local.id, &view).unwrap();
        assert!(
            fs::read_to_string(settings.join("projects.json"))
                .unwrap()
                .contains("private text")
        );
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn snapshot_restore_and_conflict() {
        let settings = std::env::temp_dir().join(format!("kitweft-backup-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), r#"{"/project":"A"}"#).unwrap();
        fs::write(
            settings.join("last-workspace.json"),
            local_project(r#"{"root":"/project","file":null}"#),
        )
        .unwrap();
        let snapshot = create(&settings).unwrap();
        assert_eq!(snapshot.files, 2);
        assert_eq!(list(&settings).unwrap().len(), 1);
        fs::write(settings.join("groups.json"), r#"{"/project":"B"}"#).unwrap();
        let p = preview(&settings, &snapshot.id, "groups.json").unwrap();
        assert_eq!(
            (p.before.as_str(), p.after.as_str()),
            ("1 groups", "1 groups")
        );
        fs::write(settings.join("groups.json"), r#"{"/project":"C"}"#).unwrap();
        assert_eq!(
            restore(&settings, &snapshot.id, &p).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            fs::read_to_string(settings.join("groups.json")).unwrap(),
            r#"{"/project":"C"}"#
        );
        let p = preview(&settings, &snapshot.id, "groups.json").unwrap();
        let recovery = restore(&settings, &snapshot.id, &p).unwrap().unwrap();
        assert_eq!(fs::read_to_string(recovery).unwrap(), r#"{"/project":"C"}"#);
        assert_eq!(
            fs::read_to_string(settings.join("groups.json")).unwrap(),
            r#"{"/project":"A"}"#
        );
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn corrupt_or_unlisted_data_is_rejected() {
        let settings = std::env::temp_dir().join(format!("kitweft-corrupt-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), r#"{"/project":"A"}"#).unwrap();
        let backup = create(&settings).unwrap();
        let path = snapshot_path(&settings, &backup.id).unwrap();
        let raw = fs::read_to_string(&path).unwrap().replace("A", "B");
        fs::write(path, raw).unwrap();
        assert!(preview(&settings, &backup.id, "groups.json").is_err());
        assert_eq!(list(&settings).unwrap().len(), 0);
        assert!(preview(&settings, &backup.id, "secret.env").is_err());
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn restores_absent_file_without_overwriting_new_file() {
        let settings = std::env::temp_dir().join(format!("kitweft-absent-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), "{}").unwrap();
        let backup = create(&settings).unwrap();
        fs::remove_file(settings.join("groups.json")).unwrap();
        let preview = preview(&settings, &backup.id, "groups.json").unwrap();
        fs::write(settings.join("groups.json"), "{\"new\":\"value\"}").unwrap();
        assert!(restore(&settings, &backup.id, &preview).is_err());
        assert_eq!(
            fs::read_to_string(settings.join("groups.json")).unwrap(),
            "{\"new\":\"value\"}"
        );
        fs::remove_file(settings.join("groups.json")).unwrap();
        restore(&settings, &backup.id, &preview).unwrap();
        assert_eq!(
            fs::read_to_string(settings.join("groups.json")).unwrap(),
            "{}"
        );
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn damaged_current_settings_can_be_restored() {
        let settings = std::env::temp_dir().join(format!("kitweft-damaged-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        let file = settings.join("groups.json");
        fs::write(&file, "{}").unwrap();
        let saved = create(&settings).unwrap();
        fs::write(&file, "{").unwrap();
        let view = preview(&settings, &saved.id, "groups.json").unwrap();
        assert_eq!(view.before, "Invalid local settings");
        let recovery = restore(&settings, &saved.id, &view).unwrap().unwrap();
        assert_eq!(fs::read_to_string(recovery).unwrap(), "{");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn old_temp_and_future_snapshots_do_not_delete_new_one() {
        let settings =
            std::env::temp_dir().join(format!("kitweft-retention-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), "{}").unwrap();
        let first = create(&settings).unwrap();
        let original: Value = serde_json::from_slice(
            &fs::read(snapshot_path(&settings, &first.id).unwrap()).unwrap(),
        )
        .unwrap();
        for index in 0..MAX_BACKUPS {
            let id = format!("b99999999999999999999-{index}");
            let mut future = original.clone();
            future["id"] = Value::String(id.clone());
            write_private(
                &snapshot_path(&settings, &id).unwrap(),
                &serialized(&future).unwrap(),
            )
            .unwrap();
        }
        fs::write(
            settings.join("groups.restore-previous.tmp"),
            "left from a crash",
        )
        .unwrap();
        let new = create(&settings).unwrap();
        assert!(snapshot_path(&settings, &new.id).unwrap().is_file());
        assert!(
            list(&settings)
                .unwrap()
                .iter()
                .any(|item| item.id == new.id)
        );
        fs::write(settings.join("groups.json"), "{").unwrap();
        let view = preview(&settings, &new.id, "groups.json").unwrap();
        restore(&settings, &new.id, &view).unwrap();
        assert_eq!(list(&settings).unwrap().len(), MAX_BACKUPS);
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn concurrent_snapshots_have_distinct_ids() {
        let settings =
            std::env::temp_dir().join(format!("kitweft-parallel-{}", std::process::id()));
        fs::create_dir(&settings).unwrap();
        fs::write(settings.join("groups.json"), "{}").unwrap();
        let a = settings.clone();
        let b = settings.clone();
        let left = std::thread::spawn(move || create(&a).unwrap());
        let right = std::thread::spawn(move || create(&b).unwrap());
        let left = left.join().unwrap();
        let right = right.join().unwrap();
        assert_ne!(left.id, right.id);
        assert_eq!(list(&settings).unwrap().len(), 2);
        fs::remove_dir_all(settings).unwrap();
    }
    #[test]
    fn exchange_checks_the_exact_bytes_being_copied() {
        let root = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("groups.json"), "{}").unwrap();
        let private = create(&root).unwrap();
        assert!(!shareable_at(&backup_dir(&root).unwrap(), &private.id).unwrap());
        let saved = create_shareable(&root).unwrap();
        let dir = backup_dir(&root).unwrap();
        let dest = imported_dir(&root).unwrap();
        let bytes = read_snapshot(&dir, &saved.id).unwrap();
        let envelope: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(shareable_at(&dir, &saved.id).unwrap());
        assert!(bytes.starts_with(br#"{"checksum":"#));
        for change in [
            "private",
            "missing",
            "extra",
            "credential",
            "duplicate",
            "nested",
            "array",
        ] {
            let mut value = envelope.clone();
            match change {
                "private" => value["shareable"] = json!(false),
                "missing" => {
                    value.as_object_mut().unwrap().remove("shareable");
                }
                "extra" => value["note"] = json!("private"),
                "nested" | "array" => {
                    value["payload"]["groups.json"]["group"] = if change == "nested" {
                        json!({"inner":"token=example"})
                    } else {
                        json!(["token=example"])
                    };
                    value["checksum"] = json!(fingerprint(&serialized(&value["payload"]).unwrap()));
                }
                "credential" => {
                    value["payload"]["groups.json"]["group"] = json!("token=example");
                    value["checksum"] = json!(fingerprint(&serialized(&value["payload"]).unwrap()));
                }
                _ => {}
            }
            let mut raw = serialized(&value).unwrap();
            if change == "duplicate" {
                raw.splice(1..1, br#""payload":{"private":"note"},"#.iter().copied());
            }
            fs::write(snapshot_in(&dir, &saved.id).unwrap(), raw).unwrap();
            assert!(copy_new(&dir, &dest, &saved.id).is_err(), "{change}");
            assert!(!snapshot_in(&dest, &saved.id).unwrap().exists());
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn comparison_shows_both_sides_and_masks_private_values() {
        let old =
            json!({"old":"removed","both":"before","secret":"token=private","same":"unchanged"});
        let next = json!({"new":"added","both":"after","same":"unchanged"});
        assert_eq!(
            differences("groups.json", Some(&old), &next),
            [
                "~ both · before → after",
                "+ new · added",
                "− old · removed",
                "− secret · [redacted]"
            ]
        );
        assert_eq!(
            differences("projects.json", Some(&old), &next),
            ["Private content differs · details hidden"]
        );
        assert_eq!(
            differences("groups.json", Some(&old), &old),
            ["No content changes"]
        );
    }
    #[test]
    fn restore_rejects_substituted_snapshot_even_when_counts_are_identical() {
        let root = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&root).unwrap();
        let file = root.join("groups.json");
        fs::write(&file, r#"{"project":"first"}"#).unwrap();
        let first = create_shareable(&root).unwrap();
        fs::write(&file, r#"{"project":"second"}"#).unwrap();
        let next = create_shareable(&root).unwrap();
        let review = preview(&root, &first.id, "groups.json").unwrap();
        assert!(!format!("{review:?}").contains("second"));
        assert!(restore(&root, &next.id, &review).is_err());
        let mut replacement: Value =
            serde_json::from_slice(&read_snapshot(&backup_dir(&root).unwrap(), &next.id).unwrap())
                .unwrap();
        replacement["id"] = json!(first.id);
        fs::write(
            snapshot_path(&root, &first.id).unwrap(),
            serialized(&replacement).unwrap(),
        )
        .unwrap();
        assert!(restore(&root, &first.id, &review).is_err());
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"project":"second"}"#
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn folder_exchange_is_explicit_and_reversible() {
        let base = std::env::temp_dir().join(format!("kitweft-exchange-{}", std::process::id()));
        let local = base.join("local");
        let other = base.join("other");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(local.join("groups.json"), "{}").unwrap();
        let first = create_shareable(&local).unwrap();
        assert_eq!(
            exchange(&local, &other).unwrap(),
            Exchange {
                exported: 1,
                imported: 0,
                skipped: 0
            }
        );
        assert_eq!(
            exchange(&local, &other).unwrap(),
            Exchange {
                exported: 0,
                imported: 0,
                skipped: 0
            }
        );
        let remote_settings = base.join("second");
        fs::create_dir(&remote_settings).unwrap();
        fs::write(
            remote_settings.join("groups.json"),
            r#"{"/project":"Mobile"}"#,
        )
        .unwrap();
        let second = create_shareable(&remote_settings).unwrap();
        fs::copy(
            snapshot_path(&remote_settings, &second.id).unwrap(),
            other.join(format!("{}.json", second.id)),
        )
        .unwrap();
        assert_eq!(
            exchange(&local, &other).unwrap(),
            Exchange {
                exported: 0,
                imported: 1,
                skipped: 0
            }
        );
        let imported = preview(&local, &second.id, "groups.json").unwrap();
        assert_eq!(imported.after, "1 groups");
        assert!(snapshot_path(&local, &first.id).unwrap().exists());
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn exchange_rejects_tamper_conflict_and_symlink() {
        let base =
            std::env::temp_dir().join(format!("kitweft-exchange-bad-{}", std::process::id()));
        let local = base.join("local");
        let other = base.join("other");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(local.join("groups.json"), "{}").unwrap();
        let first = create_shareable(&local).unwrap();
        let remote = other.join(format!("{}.json", first.id));
        fs::write(&remote, "{").unwrap();
        assert!(exchange(&local, &other).is_err());
        assert_eq!(fs::read_to_string(&remote).unwrap(), "{");
        let source = fs::read(snapshot_path(&local, &first.id).unwrap()).unwrap();
        let mut edited: Value = serde_json::from_slice(&source).unwrap();
        edited["created_ms"] = Value::from(42);
        fs::write(&remote, serialized(&edited).unwrap()).unwrap();
        assert_eq!(
            exchange(&local, &other).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            fs::read(snapshot_path(&local, &first.id).unwrap()).unwrap(),
            source
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, base.join("link")).unwrap();
            assert!(exchange(&local, &base.join("link")).is_err());
        }
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn imported_future_archive_does_not_evict_local_backup() {
        let base = std::env::temp_dir().join(format!("kitweft-archive-{}", std::process::id()));
        let local = base.join("local");
        let other = base.join("other");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(local.join("groups.json"), "{}").unwrap();
        let first = create_shareable(&local).unwrap();
        let original: Value =
            serde_json::from_slice(&fs::read(snapshot_path(&local, &first.id).unwrap()).unwrap())
                .unwrap();
        for index in 0..201 {
            let id = format!("b99999999999999999999-{index:03}");
            let mut snapshot = original.clone();
            snapshot["id"] = Value::String(id.clone());
            write_private(
                &other.join(format!("{id}.json")),
                &serialized(&snapshot).unwrap(),
            )
            .unwrap();
        }
        let result = exchange(&local, &other).unwrap();
        assert_eq!(result.imported, MAX_BACKUPS);
        create(&local).unwrap();
        assert!(snapshot_path(&local, &first.id).unwrap().is_file());
        assert_eq!(list_at(&local.join("backups")).unwrap().len(), 2);
        assert_eq!(
            list_at(&local.join("imported-backups")).unwrap().len(),
            MAX_BACKUPS
        );
        assert_eq!(exchange(&local, &other).unwrap().imported, 0);
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn corrupt_local_snapshot_is_reported_and_skipped() {
        let base =
            std::env::temp_dir().join(format!("kitweft-local-corrupt-{}", std::process::id()));
        let local = base.join("local");
        let other = base.join("other");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(local.join("groups.json"), "{}").unwrap();
        let broken = create(&local).unwrap();
        fs::write(snapshot_path(&local, &broken.id).unwrap(), "{").unwrap();
        let good = create_shareable(&local).unwrap();
        let result = exchange(&local, &other).unwrap();
        assert_eq!(result.skipped, 1);
        assert_eq!(result.exported, 1);
        assert_eq!(
            fs::read_to_string(snapshot_path(&local, &broken.id).unwrap()).unwrap(),
            "{"
        );
        assert!(other.join(format!("{}.json", good.id)).is_file());
        fs::remove_dir_all(base).unwrap();
    }
}

#[cfg(test)]
mod private_category_tests {
    use super::*;
    #[test]
    fn selected_memory_and_workflow_remain_private_and_restore_one_file() {
        let root = std::env::temp_dir().join(format!("kw-private-backup-{}", std::process::id()));
        let settings = root.join("settings");
        fs::create_dir_all(settings.join("memory")).unwrap();
        fs::create_dir(settings.join("workflows")).unwrap();
        let note = "memory/global.json";
        fs::write(
            settings.join(note),
            r#"[{"title":"A","summary":"Local","source":"test","scope":"global"}]"#,
        )
        .unwrap();
        fs::write(
            settings.join("workflows/build.json"),
            r#"{"tasks":[{"id":"check","command":"cargo test"}]}"#,
        )
        .unwrap();
        let (snap, _) = create_selected(&settings, &[note, "workflows/build.json"]).unwrap();
        assert_eq!(snap.files, 2);
        let shared = root.join("shared");
        fs::create_dir(&shared).unwrap();
        assert_eq!(exchange(&settings, &shared).unwrap().exported, 0);
        fs::write(
            settings.join(note),
            r#"[{"title":"B","summary":"Changed","source":"test","scope":"global"}]"#,
        )
        .unwrap();
        let view = preview(&settings, &snap.id, note).unwrap();
        let recovery = restore(&settings, &snap.id, &view).unwrap().unwrap();
        assert!(recovery.is_file());
        assert!(
            fs::read_to_string(settings.join(note))
                .unwrap()
                .contains("Local")
        );
        assert!(
            fs::read_to_string(settings.join("workflows/build.json"))
                .unwrap()
                .contains("cargo test")
        );
        assert!(create_selected(&settings, &["memory/../secret.json"]).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
