//! Explicit editor-tab paths only. No document text or command replay.
use serde_json::json;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

pub fn file(root: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::other("User folder unavailable"))?;
    Ok(PathBuf::from(home)
        .join(".kitweft/tabs")
        .join(format!("{}.json", crate::usage::project_id(&root))))
}
fn relative(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    let rel = path
        .strip_prefix(root)
        .map_err(|_| io::Error::other("Tab outside project"))?;
    if !path.is_file() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(io::Error::other("Invalid tab file"));
    }
    Ok(rel.to_owned())
}
fn remember_at(
    file: &Path,
    root: &Path,
    tabs: &[PathBuf],
    active: &Path,
    split: Option<&Path>,
) -> io::Result<()> {
    let root = root.canonicalize()?;
    if tabs.is_empty() || tabs.len() > 16 {
        return Err(io::Error::other("Remember 1 to 16 tabs"));
    }
    let paths = tabs
        .iter()
        .map(|p| relative(&root, p))
        .collect::<io::Result<Vec<_>>>()?;
    let selected = relative(&root, active)?;
    if !paths.contains(&selected) {
        return Err(io::Error::other("Active tab missing"));
    }
    let split = split.map(|path| relative(&root, path)).transpose()?;
    if split
        .as_ref()
        .is_some_and(|p| p == &selected || !paths.contains(p))
    {
        return Err(io::Error::other("Invalid split tab"));
    }
    let folder = file
        .parent()
        .ok_or_else(|| io::Error::other("Missing settings folder"))?;
    fs::create_dir_all(folder)?;
    let (temp, out) = crate::private_temp(folder)?;
    let result = (|| -> io::Result<()> {
        let names = paths
            .iter()
            .map(|p| p.to_str().ok_or_else(|| io::Error::other("Non-UTF8 path")))
            .collect::<io::Result<Vec<_>>>()?;
        serde_json::to_writer(
            &out,
            &json!({"root":root,"tabs":names,"split":split,"active":selected.to_str().ok_or_else(||io::Error::other("Non-UTF8 path"))?}),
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
pub fn remember(
    root: &Path,
    tabs: &[PathBuf],
    active: &Path,
    split: Option<&Path>,
) -> io::Result<()> {
    remember_at(&file(root)?, root, tabs, active, split)
}
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    pub paths: Vec<PathBuf>,
    pub active: PathBuf,
    pub split: Option<PathBuf>,
}
fn restore_at(file: &Path, root: &Path) -> io::Result<Layout> {
    let root = root.canonicalize()?;
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 65536 {
        return Err(io::Error::other("Invalid tab record"));
    }
    let value: serde_json::Value = serde_json::from_slice(&fs::read(file)?)?;
    if value["root"].as_str() != root.to_str() {
        return Err(io::Error::other("Tab record belongs to another project"));
    }
    let names = value["tabs"]
        .as_array()
        .ok_or_else(|| io::Error::other("Invalid tab record"))?;
    if names.is_empty() || names.len() > 16 {
        return Err(io::Error::other("Invalid tab count"));
    }
    let mut paths = Vec::new();
    for name in names {
        let name = name
            .as_str()
            .ok_or_else(|| io::Error::other("Invalid tab path"))?;
        let rel = Path::new(name);
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(io::Error::other("Invalid tab path"));
        }
        let path = root.join(rel);
        if relative(&root, &path).is_ok() {
            paths.push(path);
        }
    }
    let active = value["active"]
        .as_str()
        .ok_or_else(|| io::Error::other("Invalid active tab"))?;
    let active = root.join(active);
    let active = if paths.contains(&active) {
        active
    } else {
        paths
            .last()
            .cloned()
            .ok_or_else(|| io::Error::other("No saved tabs available"))?
    };
    let split = value["split"]
        .as_str()
        .map(|s| root.join(s))
        .filter(|path| path != &active && paths.contains(path));
    Ok(Layout {
        paths,
        active,
        split,
    })
}
pub fn restore(root: &Path) -> io::Result<Layout> {
    restore_at(&file(root)?, root)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_paths_are_project_bound_and_never_contain_text() {
        let root = std::env::temp_dir().join(format!(
            "kw-tabs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let tab = root.join("a.rs");
        let record = root.join("tabs.json");
        fs::write(&tab, "secret document content").unwrap();
        remember_at(&record, &root, std::slice::from_ref(&tab), &tab, None).unwrap();
        assert!(
            !fs::read_to_string(&record)
                .unwrap()
                .contains("secret document content")
        );
        assert_eq!(restore_at(&record, &root).unwrap().active, tab);
        let gone = root.join("gone.rs");
        fs::write(&gone, "gone").unwrap();
        remember_at(
            &record,
            &root,
            &[tab.clone(), gone.clone()],
            &gone,
            Some(&tab),
        )
        .unwrap();
        assert_eq!(
            restore_at(&record, &root).unwrap().split.as_ref(),
            Some(&tab)
        );
        assert!(remember_at(&record, &root, std::slice::from_ref(&tab), &tab, Some(&tab)).is_err());
        fs::remove_file(&gone).unwrap();
        assert_eq!(
            restore_at(&record, &root).unwrap(),
            Layout {
                paths: vec![tab.clone()],
                active: tab.clone(),
                split: None
            }
        );
        let outside = root.parent().unwrap().join("outside.rs");
        assert!(remember_at(&record, &root, &[outside], &tab, None).is_err());
        fs::write(
            &record,
            json!({"root":root,"tabs":["../escape"],"active":"../escape"}).to_string(),
        )
        .unwrap();
        assert!(restore_at(&record, &root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
