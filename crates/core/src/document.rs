use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Build a new UTF-8 snapshot while retaining the caller's previous undo snapshot.
pub fn splice(text: &str, range: std::ops::Range<usize>, inserted: &str) -> Option<String> {
    text.get(range.clone())?;
    let mut updated =
        String::with_capacity((text.len() - range.len()).checked_add(inserted.len())?);
    updated.push_str(&text[..range.start]);
    updated.push_str(inserted);
    updated.push_str(&text[range.end..]);
    Some(updated)
}

/// Replace ordered, disjoint UTF-8 byte ranges as one undoable snapshot.
pub fn splice_many(
    text: &str,
    ranges: &[std::ops::Range<usize>],
    inserted: &str,
) -> Option<String> {
    let mut size = text.len();
    let mut previous = 0;
    for range in ranges {
        if range.start < previous || text.get(range.clone()).is_none() {
            return None;
        }
        size = size.checked_sub(range.len())?.checked_add(inserted.len())?;
        previous = range.end;
    }
    if size > 16 * 1024 * 1024 {
        return None;
    }
    let mut out = String::with_capacity(size);
    previous = 0;
    for range in ranges {
        out.push_str(&text[previous..range.start]);
        out.push_str(inserted);
        previous = range.end;
    }
    out.push_str(&text[previous..]);
    Some(out)
}

pub struct Document {
    root: PathBuf,
    path: PathBuf,
    text: String,
}

impl Document {
    pub fn open(root: &Path, path: &Path) -> io::Result<Self> {
        let (root, path) = checked_path(root, path)?;
        let text = fs::read_to_string(&path)?;
        Ok(Self { root, path, text })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn save(&mut self, text: &str) -> io::Result<()> {
        crate::policy::check(&self.root, crate::policy::Action::EditorWrite)?;
        let (_, path) = checked_path(&self.root, &self.path)?;
        if fs::read_to_string(&path)? != self.text {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "file changed outside the editor",
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent"))?;
        let permissions = fs::metadata(&path)?.permissions();
        let mut last_error = None;
        for attempt in 0..8 {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let temp = parent.join(format!(
                ".kitweft-{}-{stamp}-{attempt}.tmp",
                std::process::id()
            ));
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(mut file) => {
                    let outcome = (|| {
                        file.set_permissions(permissions)?;
                        file.write_all(text.as_bytes())?;
                        file.sync_all()?;
                        // shortcut: a concurrent writer between this check and rename can still race; use OS file handles when cross-process locking is added.
                        if fs::read_to_string(&path)? != self.text {
                            return Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                "file changed outside the editor",
                            ));
                        }
                        let (_, destination) = checked_path(&self.root, &self.path)?;
                        crate::policy::check(&self.root, crate::policy::Action::EditorWrite)?;
                        fs::rename(&temp, destination)?;
                        Ok(())
                    })();
                    if outcome.is_err() {
                        let _ = fs::remove_file(&temp);
                    } else {
                        self.text = text.to_owned();
                    }
                    return outcome;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    last_error = Some(error)
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::AlreadyExists, "temporary file unavailable")
        }))
    }
}

pub(crate) fn checked_path(root: &Path, path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let result = checked_metadata_path(root, path)?;
    crate::policy::check(&result.0, crate::policy::Action::EditorRead)?;
    Ok(result)
}

/// Path containment for identity comparisons that do not open file contents.
pub(crate) fn checked_metadata_path(root: &Path, path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    if !root.is_absolute() || !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "paths must be absolute",
        ));
    }
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "file outside project"))?;
    if relative.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path is project root",
        ));
    }
    let canonical_root = root.canonicalize()?;
    let mut resolved = canonical_root.clone();
    for component in relative.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid file path",
                ));
            }
        }
        if fs::symlink_metadata(&resolved)?.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "symbolic links are not editable",
            ));
        }
    }
    if !resolved.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok((canonical_root, resolved))
}

#[cfg(test)]
mod tests {
    #[test]
    fn multi_splice_preserves_utf8_and_rejects_overlap() {
        assert_eq!(
            super::splice_many("🦀 x 🦀", &[0..4, 7..11], "한"),
            Some("한 x 한".into())
        );
        assert!(super::splice_many("🦀 x 🦀", &[0..4, 3..5], "a").is_none());
        assert!(super::splice_many("🦀 x 🦀", std::slice::from_ref(&(1..4)), "a").is_none());
        let first = super::splice_many("foo foo", &[0..3, 4..7], "b").unwrap();
        let second = super::splice_many(&first, &[1..1, 3..3], "a").unwrap();
        let third = super::splice_many(&second, &[2..2, 5..5], "r").unwrap();
        assert_eq!(third, "bar bar");
        assert!(
            super::splice_many(
                "a",
                std::slice::from_ref(&(0..1)),
                &"x".repeat(16 * 1024 * 1024 + 1)
            )
            .is_none()
        );
    }
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn edit_preserves_utf8_boundaries_and_previous_snapshot() {
        let old = "a한글\r\n";
        assert_eq!(splice(old, 1..7, "🦀").unwrap(), "a🦀\r\n");
        assert_eq!(splice(old, 1..1, "b").unwrap(), "ab한글\r\n");
        assert!(splice(old, 2..3, "x").is_none());
        assert!(splice(old, 0..usize::MAX, "").is_none());
        assert_eq!(old, "a한글\r\n");
    }

    fn project() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kitweft-document-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn preserves_text_and_rejects_external_change() {
        let root = project();
        let path = root.join("한글.rs");
        fs::write(&path, "첫째\r\n둘째\r\n").unwrap();
        let mut document = Document::open(&root, &path).unwrap();
        assert_eq!(document.text(), "첫째\r\n둘째\r\n");
        document.save("셋째\r\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "셋째\r\n");
        fs::write(&path, "외부 수정").unwrap();
        assert_eq!(
            document.save("덮어쓰기").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "외부 수정");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_escape_and_symlink() {
        let root = project();
        let outside = project();
        let path = outside.join("secret");
        fs::write(&path, "secret").unwrap();
        assert!(Document::open(&root, &path).is_err());
        assert!(Document::open(&root, &root.join("../x")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, root.join("link")).unwrap();
            assert_eq!(
                Document::open(&root, &root.join("link"))
                    .err()
                    .unwrap()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
