//! Advisory directory matches. These hints never grant access or move settings.
use super::Project;
use crate::usage::path_id;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Candidate {
    path: PathBuf,
    id: String,
}
impl Candidate {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn validate(&self) -> io::Result<()> {
        if self.path.canonicalize()? != self.path || identity(&self.path).as_ref() != Some(&self.id)
        {
            return Err(io::Error::other("Suggested project changed. Scan again."));
        }
        Ok(())
    }
}

#[cfg(unix)]
fn identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_dir() {
        return None;
    }
    let created = meta
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("{}-{}-{created}", meta.dev(), meta.ino()))
}
#[cfg(windows)]
fn identity(path: &Path) -> Option<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };
    if !path.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let dir = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the directory handle is live and info is a writable Win32 record.
    if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    let birth = (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
        | u64::from(info.ftCreationTime.dwLowDateTime);
    (index != 0 && birth != 0).then(|| format!("{}-{index}-{birth}", info.dwVolumeSerialNumber))
}
#[cfg(not(any(unix, windows)))]
fn identity(_: &Path) -> Option<String> {
    None
}

pub fn detect(
    settings: &Path,
    root: &Path,
    items: &[Project],
    missing: &BTreeSet<PathBuf>,
) -> io::Result<BTreeMap<PathBuf, Candidate>> {
    let root = root.canonicalize()?;
    if !settings.is_absolute() || settings.is_symlink() || !settings.is_dir() {
        return Err(io::Error::other("Invalid settings directory"));
    }
    let file = settings.join(format!("project-locations-{:016x}.json", path_id(&root)));
    let prior = super::details(&file)?;
    let mut next = serde_json::json!({});
    let mut old = BTreeMap::<String, Vec<PathBuf>>::new();
    let mut live = BTreeMap::<String, Vec<PathBuf>>::new();
    let mut keys = BTreeSet::new();
    for path in missing.iter().chain(items.iter().map(|item| &item.path)) {
        if !path.starts_with(&root) {
            continue;
        }
        let key = format!("{:016x}", path_id(path));
        if !keys.insert(key.clone()) {
            return Err(io::Error::other("Ambiguous location key"));
        }
        let id = if missing.contains(path) {
            let Some(id) = prior[&key].as_str() else {
                continue;
            };
            old.entry(id.into()).or_default().push(path.clone());
            id.to_owned()
        } else {
            let Some(id) = identity(path) else { continue };
            live.entry(id.clone()).or_default().push(path.clone());
            id
        };
        next[key] = id.into();
    }
    if next != prior {
        super::update_file(&file, |current| {
            if *current != prior {
                return Err(io::Error::other("Location index changed. Scan again."));
            }
            *current = next;
            Ok(())
        })?;
    }
    let mut result = BTreeMap::new();
    for (id, sources) in old {
        if let [from] = sources.as_slice()
            && let Some([to]) = live.get(&id).map(Vec::as_slice)
        {
            result.insert(
                from.clone(),
                Candidate {
                    path: to.clone(),
                    id,
                },
            );
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn moved_directory_is_a_hint_only_and_replacement_invalidates_it() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-location-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let settings = root.join("settings");
        fs::create_dir(&settings).unwrap();
        let a = root.join("original");
        let b = root.join("이동");
        fs::create_dir(&a).unwrap();
        let project = |path: &Path| Project {
            path: path.into(),
            stack: "Rust".into(),
            group: "".into(),
        };
        let run = |p: &Path, missing: &BTreeSet<PathBuf>| {
            detect(&settings, &root, &[project(p)], missing).unwrap()
        };
        assert!(run(&a, &BTreeSet::new()).is_empty());
        fs::rename(&a, &b).unwrap();
        let missing = BTreeSet::from([a.clone()]);
        if identity(&b).is_none() {
            assert!(run(&b, &missing).is_empty());
            fs::remove_dir_all(root).unwrap();
            return;
        }
        let first = run(&b, &missing);
        let hint = first.get(&a).unwrap();
        assert_eq!(hint.path(), b);
        hint.validate().unwrap();
        assert!(run(&b, &missing).contains_key(&a));
        assert!(!settings.join("projects.json").exists());
        let third = root.join("third");
        fs::rename(&b, &third).unwrap();
        let both = BTreeSet::from([a.clone(), b.clone()]);
        assert!(
            run(&third, &both).is_empty(),
            "multiple old paths must not be guessed"
        );
        fs::rename(&third, &b).unwrap();
        fs::rename(&b, root.join("elsewhere")).unwrap();
        fs::create_dir(&b).unwrap();
        assert!(hint.validate().is_err());
        assert!(run(&b, &missing).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
