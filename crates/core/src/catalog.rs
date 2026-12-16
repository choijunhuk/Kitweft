//! Local project discovery uses markers only. It never runs tools found in a repository.
pub mod locations;
pub mod relations;
use crate::project::{describe, entries};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Project {
    pub path: PathBuf,
    pub stack: String,
    pub group: String,
}

fn pointer(path: &Path, prefix: &str) -> Option<PathBuf> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    let location = text.trim().strip_prefix(prefix)?.trim();
    if location.is_empty() || location.contains('\n') {
        return None;
    }
    path.parent()?.join(location).canonicalize().ok()
}

pub(crate) fn repository(path: &Path) -> Option<PathBuf> {
    let git = path.join(".git");
    if git.symlink_metadata().ok()?.is_dir() {
        return git.canonicalize().ok();
    }
    let target = pointer(&git, "gitdir:")?;
    let common = pointer(&target.join("commondir"), "")?;
    if target.parent() != Some(common.join("worktrees").as_path())
        || pointer(&target.join("gitdir"), "")? != git
    {
        return None;
    }
    Some(common)
}

fn group_key(path: &Path) -> String {
    let id = repository(path)
        .and_then(|p| p.parent().map(Path::to_owned))
        .unwrap_or_else(|| path.to_owned());
    id.display().to_string()
}

#[derive(Default)]
pub struct Catalog {
    pub items: Vec<Project>,
    pub skipped: usize,
    pub limited: bool,
}

pub fn scan(root: &Path) -> io::Result<Catalog> {
    let root = root.canonicalize()?;
    let mut result = Catalog::default();
    let mut stack = vec![root.clone()];
    let mut visited = 0;
    while let Some(path) = stack.pop() {
        visited += 1;
        if visited > 10_000 {
            result.limited = true;
            break;
        }
        if !path.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !path.canonicalize().is_ok_and(|p| p.starts_with(&root))
        {
            result.skipped += 1;
            continue;
        }
        let children = match entries(&path) {
            Ok(children) => children,
            Err(e) if path == root => return Err(e),
            Err(_) => {
                result.skipped += 1;
                continue;
            }
        };
        if path != root
            && children
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == "pyvenv.cfg") && p.is_file())
        {
            continue;
        }
        let stack_name = crate::project::describe_directory(&path, Some(&children));
        let unity = stack_name.split(" · ").any(|s| s == "Unity");
        if path == root || stack_name != "Folder" {
            result.items.push(Project {
                group: group_key(&path),
                path: path.clone(),
                stack: stack_name,
            });
        }
        stack.extend(children.into_iter().filter(|p| {
            p.is_dir()
                && !(unity
                    && matches!(
                        p.file_name().and_then(|n| n.to_str()),
                        Some("Temp" | "Logs" | "obj" | "UserSettings" | "Build" | "Builds")
                    ))
                && !matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some(".omc" | ".cache" | ".gradle" | ".godot" | "dist" | "build" | "vendor")
                )
        }));
    }
    result.items.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

fn included_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    let folder = root.join(path).canonicalize()?;
    let relative = folder
        .strip_prefix(&root)
        .map_err(|_| io::Error::other("Choose a folder under the scanned root"))?;
    if relative.as_os_str().is_empty()
        || !folder.is_dir()
        || relative
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err(io::Error::other(
            "Choose a project folder outside Git metadata",
        ));
    }
    Ok(folder)
}

pub fn include_folder(file: &Path, root: &Path, path: &Path, include: bool) -> io::Result<()> {
    let path = included_path(root, path)?;
    let key = path
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
    update_file(file, |data| {
        if !include && data.get(key).is_none() {
            return Ok(());
        }
        let entry = &mut data[key];
        if !entry.is_null() && !entry.is_object() {
            return Err(io::Error::other("Invalid project metadata"));
        }
        if include {
            entry["included"] = true.into();
        } else if let Some(object) = entry.as_object_mut() {
            object.remove("included");
        }
        Ok(())
    })
}

pub fn apply_inclusions(index: &mut Catalog, root: &Path, meta: &serde_json::Value) {
    let Ok(root) = root.canonicalize() else {
        return;
    };
    let mut known: std::collections::BTreeSet<_> =
        index.items.iter().map(|p| p.path.clone()).collect();
    for (key, value) in meta.as_object().into_iter().flatten() {
        let path = Path::new(key);
        if value["included"] != true || !path.starts_with(&root) || known.contains(path) {
            continue;
        }
        if let Ok(folder) = included_path(&root, path)
            && folder == path
            && known.insert(folder.clone())
        {
            index.items.push(Project {
                group: group_key(&folder),
                stack: describe(&folder),
                path: folder,
            });
        }
    }
    index.items.sort_by(|a, b| a.path.cmp(&b.path));
}

pub fn apply_groups(items: &mut [Project], overrides: &BTreeMap<String, String>) {
    for p in items {
        if let Some(group) = overrides.get(&p.path.display().to_string()) {
            p.group = group.clone()
        }
    }
}

pub fn load_groups(file: &Path) -> io::Result<BTreeMap<String, String>> {
    match fs::File::open(file) {
        Ok(f) => Ok(serde_json::from_reader(f)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

pub fn set_group(file: &Path, path: &Path, name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.chars().any(char::is_control) || name.len() > 256 {
        return Err(io::Error::other("Use a short, single-line group name"));
    }
    let mut result = String::new();
    update_file(file, |data| {
        let mut groups: BTreeMap<String, String> = serde_json::from_value(data.clone())?;
        let key = path
            .to_str()
            .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
        if name.is_empty() {
            groups.remove(key);
            result = group_key(path);
        } else {
            groups.insert(key.into(), name.into());
            result = name.into();
        }
        *data = serde_json::to_value(groups)?;
        Ok(())
    })?;
    Ok(result)
}

pub(crate) fn update_file(
    file: &Path,
    mutate: impl FnOnce(&mut serde_json::Value) -> io::Result<()>,
) -> io::Result<()> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("No settings directory"))?;
    fs::create_dir_all(parent)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(file.with_extension("lock"))?;
    let _guard = crate::settings_lock(lock)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temp = file.with_extension(format!("{}-{stamp}.tmp", std::process::id()));
    let guard = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let write = || -> io::Result<()> {
        let mut data = read_object(file)?;
        mutate(&mut data)?;
        serde_json::to_writer_pretty(&guard, &data)?;
        if guard.metadata()?.len() > 4 * 1024 * 1024 {
            return Err(io::Error::other("Catalog exceeds the settings size limit"));
        }
        (&guard).flush()?;
        guard.sync_all()?;
        fs::rename(&temp, file)?;
        Ok(())
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn read_object(path: &Path) -> io::Result<serde_json::Value> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(serde_json::json!({})),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return Err(io::Error::other("Invalid settings file"));
    }
    let value: serde_json::Value = serde_json::from_reader(io::BufReader::new(
        fs::File::open(path)?.take(4 * 1024 * 1024 + 1),
    ))?;
    if !value.is_object() {
        return Err(io::Error::other("Expected settings object"));
    }
    Ok(value)
}

pub fn details(file: &Path) -> io::Result<serde_json::Value> {
    read_object(file)
}

pub fn remember_discovered(file: &Path, items: &[Project]) -> io::Result<()> {
    update_file(file, |data| {
        let map = data
            .as_object_mut()
            .ok_or_else(|| io::Error::other("Invalid settings"))?;
        for item in items {
            let key = item
                .path
                .to_str()
                .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
            map.entry(key).or_insert_with(|| serde_json::json!({}));
        }
        Ok(())
    })
}

fn validate_parent(data: &serde_json::Value, key: &str, parent: Option<&str>) -> io::Result<()> {
    let mut seen = std::collections::BTreeSet::from([key]);
    let mut next = parent;
    while let Some(id) = next {
        if !seen.insert(id) {
            return Err(io::Error::other("Project links cannot form a cycle"));
        }
        if !data[id].is_object() {
            return Err(io::Error::other("Include the parent folder before linking"));
        }
        next = data[id]["parent"].as_str();
    }
    Ok(())
}

// Empty entries come from discovery and carry no user settings.
fn occupied(value: Option<&serde_json::Value>) -> bool {
    value.is_some_and(|v| !v.as_object().is_some_and(|obj| obj.is_empty()))
}

pub fn check_relink(
    metadata: &serde_json::Value,
    groups: &BTreeMap<String, String>,
    old_key: &str,
    new_key: &str,
) -> io::Result<()> {
    validate_parent(metadata, new_key, metadata[old_key]["parent"].as_str())?;
    if (occupied(metadata.get(new_key)) && metadata.get(old_key).is_some())
        || groups
            .get(new_key)
            .is_some_and(|value| groups.get(old_key) != Some(value))
    {
        return Err(io::Error::other("Replacement already has saved settings"));
    }
    if metadata.get(old_key).is_none() && !groups.contains_key(old_key) {
        return Err(io::Error::other("No saved project settings to reconnect"));
    }
    Ok(())
}

/// Reassign saved settings after the user has chosen the replacement folder.
pub fn relink(meta_file: &Path, groups_file: &Path, old: &Path, new: &Path) -> io::Result<()> {
    if old.try_exists()? || old.is_symlink() || !new.is_dir() || old == new {
        return Err(io::Error::other(
            "Choose a missing project and an existing folder",
        ));
    }
    let new = new.canonicalize()?;
    let old_key = old
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
    let new_key = new
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
    let metadata = details(meta_file)?;
    let groups = load_groups(groups_file)?;
    check_relink(&metadata, &groups, old_key, new_key)?;
    if groups.contains_key(old_key) && !groups.contains_key(new_key) {
        update_file(groups_file, |data| {
            let mut map: BTreeMap<String, String> = serde_json::from_value(data.clone())?;
            let value = map
                .get(old_key)
                .cloned()
                .ok_or_else(|| io::Error::other("Group changed"))?;
            if map.contains_key(new_key) {
                return Err(io::Error::other("Replacement group changed"));
            }
            map.insert(new_key.into(), value);
            *data = serde_json::to_value(map)?;
            Ok(())
        })?;
    }
    if metadata.get(old_key).is_some() {
        update_file(meta_file, |data| {
            validate_parent(data, new_key, data[old_key]["parent"].as_str())?;
            let map = data
                .as_object_mut()
                .ok_or_else(|| io::Error::other("Invalid settings"))?;
            if occupied(map.get(new_key)) {
                return Err(io::Error::other("Replacement metadata changed"));
            }
            let value = map
                .remove(old_key)
                .ok_or_else(|| io::Error::other("Metadata changed"))?;
            map.insert(new_key.into(), value);
            for item in map.values_mut() {
                if item["parent"].as_str() == Some(old_key) {
                    item["parent"] = new_key.into();
                }
            }
            Ok(())
        })?;
    }
    if groups.contains_key(old_key) {
        update_file(groups_file, |data| {
            let mut map: BTreeMap<String, String> = serde_json::from_value(data.clone())?;
            if map.get(new_key) != map.get(old_key) {
                return Err(io::Error::other("Group changed"));
            }
            map.remove(old_key);
            *data = serde_json::to_value(map)?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Logical parent only. A project may have many children and never inherits authority.
pub fn set_parent(
    file: &Path,
    root: &Path,
    project: &Path,
    parent: &str,
) -> io::Result<serde_json::Value> {
    let root = root.canonicalize()?;
    let project = project.canonicalize()?;
    let parent = parent.trim();
    let target = if parent.is_empty() {
        None
    } else {
        Some(root.join(parent).canonicalize()?)
    };
    if !project.starts_with(&root)
        || !project.is_dir()
        || target
            .as_ref()
            .is_some_and(|p| !p.starts_with(&root) || !p.is_dir())
    {
        return Err(io::Error::other("Select folders inside this workspace"));
    }
    let key = project
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF8 project"))?;
    let mut result = serde_json::Value::Null;
    update_file(file, |data| {
        if !data[key].is_object() {
            return Err(io::Error::other("Refresh projects first"));
        }
        if let Some(parent) = &target {
            let name = parent
                .to_str()
                .ok_or_else(|| io::Error::other("Non-UTF8 parent"))?;
            validate_parent(data, key, Some(name))?;
            data[key]["parent"] = name.into();
        } else if let Some(entry) = data[key].as_object_mut() {
            entry.remove("parent");
        }
        result = data.clone();
        Ok(())
    })?;
    Ok(result)
}

pub fn edit(
    file: &Path,
    project: &Path,
    field: &str,
    value: &str,
) -> io::Result<serde_json::Value> {
    let value = value.trim();
    if matches!(field, "log_days" | "cache_days")
        && !value.is_empty()
        && !matches!(value.parse::<u16>(), Ok(1..=3650))
    {
        return Err(io::Error::other(
            "Use 1–3650 days or clear to restore 30 days",
        ));
    }
    if !matches!(
        field,
        "favorite"
            | "archived"
            | "tags"
            | "note"
            | "icon"
            | "link"
            | "opened"
            | "log_days"
            | "cache_days"
    ) || value.len() > 4096
        || (field == "link" && !value.is_empty() && !value.starts_with("https://"))
    {
        return Err(io::Error::other(
            "Invalid metadata. Links must start with https://",
        ));
    }
    let key = project
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF8 path"))?;
    let mut snapshot = serde_json::Value::Null;
    update_file(file, |data| {
        let entry = &mut data[key];
        if !entry.is_null() && !entry.is_object() {
            return Err(io::Error::other("Corrupt project metadata"));
        }
        entry[field] = match field {
            "favorite" | "archived" => serde_json::Value::Bool(entry[field] != true),
            "opened" => serde_json::json!(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            ),
            _ => serde_json::Value::String(value.trim().to_owned()),
        };
        snapshot = data.clone();
        Ok(())
    })?;
    Ok(snapshot)
}

pub fn create_folder(root: &Path, name: &str) -> io::Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(io::Error::other("Enter one new folder name"));
    }
    let path = root.canonicalize()?.join(name);
    fs::create_dir(&path)?;
    Ok(path)
}

#[derive(Default)]
pub struct Space {
    pub newest_file: Option<std::time::SystemTime>,
    pub files: u64,
    pub cache: u64,
    pub old_cache: u64,
    pub old_logs: u64,
    pub skipped: u64,
}
pub fn retention(entry: &serde_json::Value, field: &str) -> u16 {
    entry[field]
        .as_str()
        .and_then(|s| s.parse().ok())
        .filter(|d| (1..=3650).contains(d))
        .unwrap_or(30)
}
pub fn space(root: &Path, entry: &serde_json::Value) -> io::Result<Space> {
    let log_days = retention(entry, "log_days");
    let cache_days = retention(entry, "cache_days");
    let now = std::time::SystemTime::now();
    let root = root.canonicalize()?;
    let mut queue = vec![(root.clone(), false, false)];
    let mut totals = Space::default();
    let mut count = 0;
    while let Some((folder, cache, internal)) = queue.pop() {
        if !folder.canonicalize().is_ok_and(|p| p.starts_with(&root)) {
            totals.skipped += 1;
            continue;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            totals.skipped += 1;
            continue;
        };
        for entry in entries {
            count += 1;
            if count > 200000 {
                return Err(io::Error::other("Size inspection exceeds 200,000 entries"));
            }
            let Ok(item) = entry else {
                totals.skipped += 1;
                continue;
            };
            let Ok(meta) = item.metadata() else {
                totals.skipped += 1;
                continue;
            };
            if meta.is_dir() {
                let next = cache
                    || matches!(
                        item.file_name().to_str(),
                        Some(
                            "target"
                                | "node_modules"
                                | ".next"
                                | "__pycache__"
                                | ".cache"
                                | ".venv"
                        )
                    );
                queue.push((
                    item.path(),
                    next,
                    internal
                        || matches!(
                            item.file_name().to_str(),
                            Some(".git" | "node_modules" | ".venv")
                        ),
                ));
            } else if meta.is_file() {
                let log = item
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("log"));
                let days = if log { log_days } else { cache_days };
                let modified = meta.modified().ok();
                if !internal && !cache && !log {
                    totals.newest_file = totals.newest_file.max(modified);
                }
                if !internal
                    && (log || cache)
                    && modified
                        .and_then(|m| now.duration_since(m).ok())
                        .is_some_and(|age| age.as_secs() >= u64::from(days) * 86400)
                {
                    let bytes = if log {
                        &mut totals.old_logs
                    } else {
                        &mut totals.old_cache
                    };
                    *bytes = bytes.saturating_add(meta.len());
                }
                if cache {
                    totals.cache = totals.cache.saturating_add(meta.len())
                } else {
                    totals.files = totals.files.saturating_add(meta.len())
                }
            }
        }
    }
    Ok(totals)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconnect_moves_saved_settings_without_moving_project_files() {
        let root = std::env::temp_dir().join(format!("kitweft-relink-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let old = root.join("old");
        let new = root.join("new");
        fs::create_dir(&new).unwrap();
        fs::write(new.join("file"), "data").unwrap();
        let meta = root.join("settings/projects.json");
        let groups = root.join("settings/groups.json");
        remember_discovered(
            &meta,
            &[Project {
                path: new.clone(),
                stack: "Folder".into(),
                group: "Local".into(),
            }],
        )
        .unwrap();
        assert!(details(&meta).unwrap().get(new.to_str().unwrap()).is_some());
        edit(&meta, &old, "note", "keep me").unwrap();
        set_group(&groups, &old, "Work").unwrap();
        let occupied = root.join("occupied");
        fs::create_dir(&occupied).unwrap();
        edit(&meta, &occupied, "note", "other").unwrap();
        assert!(
            check_relink(
                &details(&meta).unwrap(),
                &load_groups(&groups).unwrap(),
                old.to_str().unwrap(),
                occupied.to_str().unwrap()
            )
            .is_err()
        );
        assert!(relink(&meta, &groups, &old, &occupied).is_err());
        assert_eq!(
            details(&meta).unwrap()[old.to_str().unwrap()]["note"],
            "keep me"
        );
        relink(&meta, &groups, &old, &new).unwrap();
        assert_eq!(
            details(&meta).unwrap()[new.to_str().unwrap()]["note"],
            "keep me"
        );
        assert_eq!(load_groups(&groups).unwrap()[new.to_str().unwrap()], "Work");
        assert!(details(&meta).unwrap().get(old.to_str().unwrap()).is_none());
        assert_eq!(fs::read_to_string(new.join("file")).unwrap(), "data");
        assert!(relink(&meta, &groups, &old, &new).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn age_review_uses_separate_periods_and_never_removes_data() {
        let root = std::env::temp_dir().join(format!("kw-retention-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let project = create_folder(&root, "demo").unwrap();
        let file = root.join("meta.json");
        for invalid in ["0", "-1", "3651", "not days"] {
            assert!(edit(&file, &project, "log_days", invalid).is_err());
        }
        edit(&file, &project, "log_days", "2").unwrap();
        let data = edit(&file, &project, "cache_days", "5").unwrap();
        let entry = &data[project.to_str().unwrap()];
        for (name, age) in [
            ("target/compile.log", 3),
            ("target/a", 3),
            (".cache/b", 6),
            ("open.log", 0),
            ("node_modules/demo/index.js", 40),
            (".venv/site-packages/lib.py", 40),
            ("source.rs", 8),
            (".git/hook.log", 20),
        ] {
            let path = project.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, name).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_secs(age * 86400),
                )
                .unwrap();
        }
        let size = space(&project, entry).unwrap();
        assert_eq!((size.old_logs, size.old_cache), (18, 8));
        assert_eq!(
            size.newest_file,
            Some(
                fs::metadata(project.join("source.rs"))
                    .unwrap()
                    .modified()
                    .unwrap()
            )
        );
        assert_eq!(
            fs::read_to_string(project.join("target/compile.log")).unwrap(),
            "target/compile.log"
        );
        let data = edit(&file, &project, "log_days", "").unwrap();
        assert_eq!(
            space(&project, &data[project.to_str().unwrap()])
                .unwrap()
                .old_logs,
            0
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn metadata_and_space_never_move_or_remove_source() {
        let root = std::env::temp_dir().join(format!("kw-metadata-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        assert!(create_folder(&root, "../outside").is_err());
        let project = create_folder(&root, "demo").unwrap();
        assert!(create_folder(&root, "demo").is_err());
        fs::write(project.join("file"), "text").unwrap();
        fs::create_dir(project.join("target")).unwrap();
        fs::write(project.join("target/data"), "123").unwrap();
        let file = root.join("metadata.json");
        for field in ["favorite", "archived", "tags", "note", "icon"] {
            edit(&file, &project, field, "hello").unwrap();
        }
        let data = details(&file).unwrap();
        let entry = &data[project.to_str().unwrap()];
        assert_eq!(entry["favorite"], true);
        assert_eq!(entry["archived"], true);
        assert_eq!(entry["note"], "hello");
        assert!(edit(&file, &project, "link", "file:///secret").is_err());
        edit(&file, &project, "link", "   https://example.org  ").unwrap();
        assert_eq!(
            details(&file).unwrap()[project.to_str().unwrap()]["link"],
            "https://example.org"
        );
        #[cfg(unix)]
        {
            fs::write(root.join("outside"), "external").unwrap();
            std::os::unix::fs::symlink(root.join("outside"), project.join("external")).unwrap();
        }
        let size = space(&project, &serde_json::Value::Null).unwrap();
        assert_eq!((size.files, size.cache), (4, 3));
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn generated_trees_are_skipped_by_context_and_can_be_included_explicitly() {
        let root = std::env::temp_dir().join(format!("kw-stack-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for path in [
            "game/Temp/fake",
            "game/Library/PackageCache/package",
            "game/Logs",
            "game/obj",
            "game/Assets/real",
            "ordinary/Temp",
            "custom-env/lib/pkg",
            "venv",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
            fs::write(root.join(path).join("Cargo.toml"), "").unwrap();
        }
        fs::create_dir(root.join("game/ProjectSettings")).unwrap();
        fs::write(root.join("custom-env/pyvenv.cfg"), "home = /example").unwrap();
        let mut catalog = scan(&root).unwrap();
        let paths = catalog
            .items
            .iter()
            .map(|p| {
                p.path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            ["", "game", "game/Assets/real", "ordinary/Temp", "venv"]
        );
        let file = root.join("meta.json");
        include_folder(&file, &root, Path::new("game/Temp/fake"), true).unwrap();
        apply_inclusions(&mut catalog, &root, &details(&file).unwrap());
        assert!(
            catalog
                .items
                .iter()
                .any(|p| p.path == root.join("game/Temp/fake"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicitly_included_folders_do_not_expand_the_scan_boundary() {
        let root = std::env::temp_dir().join(format!("kw-include-{}", std::process::id()));
        let folder = root.join("target/one");
        fs::create_dir_all(folder.join("child")).unwrap();
        fs::write(folder.join("child/Cargo.toml"), "").unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        let root = root.canonicalize().unwrap();
        let file = root.join("meta.json");
        assert!(include_folder(&file, &root, Path::new(".."), true).is_err());
        assert!(include_folder(&file, &root, Path::new(".git"), true).is_err());
        include_folder(&file, &root, &folder, false).unwrap();
        assert!(details(&file).unwrap().as_object().unwrap().is_empty());
        include_folder(&file, &root, Path::new("target/one"), true).unwrap();
        let mut index = scan(&root).unwrap();
        assert_eq!(index.items.len(), 1);
        apply_inclusions(&mut index, &root, &details(&file).unwrap());
        assert_eq!(index.items.len(), 2);
        include_folder(&file, &root, &folder, false).unwrap();
        let mut index = scan(&root).unwrap();
        apply_inclusions(&mut index, &root, &details(&file).unwrap());
        assert_eq!(index.items.len(), 1);
        assert!(folder.join("child/Cargo.toml").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reconnect_cannot_make_the_replacement_its_own_ancestor() {
        let root = std::env::temp_dir().join(format!("kw-cycle-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let meta = root.join("projects.json");
        let groups = root.join("groups.json");
        let target = create_folder(&root, "target-parent").unwrap();
        let child = create_folder(&root, "child").unwrap();
        let middle = create_folder(&root, "middle").unwrap();
        remember_discovered(
            &meta,
            &[&target, &middle, &child].map(|path| Project {
                path: path.to_owned(),
                group: String::new(),
                stack: String::new(),
            }),
        )
        .unwrap();
        set_parent(&meta, &root, &middle, "target-parent").unwrap();
        for ancestor in ["target-parent", "middle"] {
            let before = set_parent(&meta, &root, &child, ancestor).unwrap();
            fs::remove_dir(&child).unwrap();
            assert!(relink(&meta, &groups, &child, &target).is_err());
            assert_eq!(details(&meta).unwrap(), before);
            fs::create_dir(&child).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn logical_links_survive_parent_moves_and_reject_cycles() {
        let root = std::env::temp_dir().join(format!("kw-relations-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let meta = root.join("projects.json");
        let parent = create_folder(&root, "suite").unwrap();
        let child = create_folder(&root, "backend").unwrap();
        let other = create_folder(&root, "notes").unwrap();
        for folder in [&parent, &child, &other] {
            include_folder(&meta, &root, folder, true).unwrap();
        }
        set_parent(&meta, &root, &child, "suite").unwrap();
        set_parent(&meta, &root, &other, "suite").unwrap();
        assert!(set_parent(&meta, &root, &parent, "backend").is_err());
        assert!(set_parent(&meta, &root, &child, "..").is_err());
        let moved = root.join("moved");
        fs::rename(&parent, &moved).unwrap();
        relink(&meta, &root.join("groups.json"), &parent, &moved).unwrap();
        let data = set_parent(&meta, &root, &other, "").unwrap();
        assert_eq!(
            data[child.to_str().unwrap()]["parent"],
            moved.to_str().unwrap()
        );
        assert!(data[other.to_str().unwrap()].get("parent").is_none());
        assert!(child.exists() && other.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_group_override_and_recovery() {
        let root = std::env::temp_dir().join(format!("kitweft-scan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let main = root.join("main");
        let linked = root.join("topic");
        let data = main.join(".git/worktrees/topic");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join(".git"), format!("gitdir: {}", data.display())).unwrap();
        fs::write(data.join("commondir"), "../..").unwrap();
        fs::write(
            data.join("gitdir"),
            linked.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        for path in ["main/web", "main/node_modules/fake", "game"] {
            fs::create_dir_all(root.join(path)).unwrap();
            fs::write(root.join(path).join("package.json"), "{}").unwrap();
        }
        let mut catalog = scan(&root).unwrap();
        assert_eq!(catalog.items.len(), 5);
        assert_eq!(
            catalog
                .items
                .iter()
                .filter(|p| p.group == main.display().to_string())
                .count(),
            2
        );
        let file = root.join("settings/groups.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file.with_extension("json.tmp"), "previous draft").unwrap();
        set_group(&file, &linked, "Mobile").unwrap();
        assert_eq!(
            fs::read_to_string(file.with_extension("json.tmp")).unwrap(),
            "previous draft"
        );
        apply_groups(&mut catalog.items, &load_groups(&file).unwrap());
        assert_eq!(
            catalog
                .items
                .iter()
                .find(|p| p.path == linked)
                .unwrap()
                .group,
            "Mobile"
        );
        assert_eq!(
            set_group(&file, &linked, "").unwrap(),
            main.display().to_string()
        );
        fs::write(&file, "broken").unwrap();
        assert!(set_group(&file, &linked, "x").is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "broken");
        fs::remove_dir_all(root).unwrap()
    }
}
