//! Locate an existing REA package without loading Codex configuration or server credentials.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Entry {
    path: PathBuf,
    bytes: Vec<u8>,
}
impl Entry {
    pub(super) fn read(workspace: &Path, path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let meta = path.symlink_metadata()?;
        if path.starts_with(workspace)
            || !meta.is_file()
            || meta.len() > MAX_CONFIG
            || path.file_name().and_then(|v| v.to_str()) != Some("rea.mjs")
        {
            return Err(io::Error::other("Invalid REA entry point"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o002 != 0 {
                return Err(io::Error::other("Unsafe REA file permissions"));
            }
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(MAX_CONFIG + 1)
            .read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_CONFIG {
            return Err(io::Error::other("Invalid REA entry size"));
        }
        Ok(Self { path, bytes })
    }
    pub(super) fn arguments(&self) -> io::Result<Vec<String>> {
        let path = self
            .path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or_else(|| io::Error::other("Unsupported REA path"))?;
        Ok(vec![path.to_owned(), "mcp".into()])
    }
}
pub(super) fn location() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Home unavailable"))?;
    Ok(home.join(".codex/tools/npm/rea/node_modules/rea-agents/scripts/rea.mjs"))
}
pub(super) fn entry(workspace: &Path) -> io::Result<Entry> {
    Entry::read(workspace, &location()?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reviewed_entry_tracks_exact_script_and_rejects_project_code() {
        use super::*;
        let dir = std::env::temp_dir().join(format!("kw-rea-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("project");
        fs::create_dir(&root).unwrap();
        let file = dir.join("rea.mjs");
        fs::write(&file, "fixture 1").unwrap();
        let a = Entry::read(&root, &file).unwrap();
        assert_eq!(
            a.arguments().unwrap(),
            [file.canonicalize().unwrap().to_str().unwrap(), "mcp"]
        );
        fs::write(&file, "fixture 2").unwrap();
        assert_ne!(a, Entry::read(&root, &file).unwrap());
        assert!(Entry::read(&dir.canonicalize().unwrap(), &file).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
