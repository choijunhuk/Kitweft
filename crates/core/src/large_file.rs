//! Bounded UTF-8 windows backed by a private disk snapshot.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
const CHUNK: usize = 64 * 1024;
const MAX_FILE: u64 = 128 * 1024 * 1024;
#[derive(Clone, Debug)]
pub struct Window {
    pub start: u64,
    pub end: u64,
    pub text: String,
}
pub struct LargeFile {
    root: PathBuf,
    path: PathBuf,
    snapshot: PathBuf,
    size: u64,
    window: Window,
}
#[derive(Debug)]
pub enum SaveOutcome {
    Ready,
    SavedNeedsReload(String),
}
impl Drop for LargeFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.snapshot);
    }
}
fn equal_files(a: &Path, b: &Path) -> io::Result<bool> {
    let mut a = File::open(a)?;
    let mut b = File::open(b)?;
    let mut remaining = a.metadata()?.len();
    if remaining != b.metadata()?.len() {
        return Ok(false);
    }
    let mut x = [0u8; CHUNK];
    let mut y = [0u8; CHUNK];
    while remaining > 0 {
        let n = remaining.min(CHUNK as u64) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        remaining -= n as u64;
    }
    Ok(true)
}
#[cfg(unix)]
fn unsupported_metadata(path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    if metadata.nlink() > 1 || metadata.uid() != unsafe { libc::geteuid() } {
        return Ok(true);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = path;
        Ok(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        #[cfg(target_os = "linux")]
        let count = unsafe { libc::listxattr(name.as_ptr(), std::ptr::null_mut(), 0) };
        #[cfg(not(target_os = "linux"))]
        let count = 0;
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if count == 0 {
            return Ok(false);
        }
        #[cfg(target_os = "linux")]
        {
            if count > 65536 {
                return Ok(true);
            }
            let mut names = vec![0u8; count as usize];
            let filled =
                unsafe { libc::listxattr(name.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
            if filled < 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(names[..filled as usize]
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .any(|n| n != b"security.selinux"));
        }
        #[cfg(not(target_os = "linux"))]
        Ok(count > 0)
    }
}
#[cfg(target_os = "linux")]
fn preserve_linux_metadata(source: &File, target: &File) -> io::Result<()> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let a = source.metadata()?;
    let b = target.metadata()?;
    if a.gid() != b.gid() && unsafe { libc::fchown(target.as_raw_fd(), u32::MAX, a.gid()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let b = target.metadata()?;
    if a.uid() != b.uid() || a.gid() != b.gid() || a.mode() != b.mode() {
        return Err(io::Error::other(
            "Could not preserve file owner, group and mode",
        ));
    }
    let label = std::ffi::CString::new("security.selinux").unwrap();
    let read_label = |file: &File| -> io::Result<Option<Vec<u8>>> {
        let n =
            unsafe { libc::fgetxattr(file.as_raw_fd(), label.as_ptr(), std::ptr::null_mut(), 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::ENODATA) {
                return Ok(None);
            }
            return Err(e);
        }
        if n > 65536 {
            return Err(io::Error::other("Security label too large"));
        }
        let mut value = vec![0u8; n as usize];
        let copied = unsafe {
            libc::fgetxattr(
                file.as_raw_fd(),
                label.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        };
        if copied != n {
            return Err(io::Error::other("Security label changed"));
        }
        Ok(Some(value))
    };
    let expected = read_label(source)?;
    if read_label(target)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Security label cannot be preserved",
        ));
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn preserve_metadata(source: &File, target: &File) -> io::Result<()> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let code = unsafe {
        libc::fcopyfile(
            source.as_raw_fd(),
            target.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    };
    if code != 0 {
        return Err(io::Error::last_os_error());
    }
    let a = source.metadata()?;
    let b = target.metadata()?;
    if a.uid() != b.uid() || a.gid() != b.gid() || a.mode() != b.mode() {
        return Err(io::Error::other(
            "Could not preserve file ownership and mode",
        ));
    }
    Ok(())
}
fn window_at(file: &Path, size: u64, start: u64) -> io::Result<Window> {
    let mut file = File::open(file)?;
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; ((size - start) as usize).min(CHUNK + 4)];
    file.read_exact(&mut bytes)?;
    let limit = bytes.len().min(CHUNK);
    let end = match std::str::from_utf8(&bytes[..limit]) {
        Ok(_) => limit,
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid UTF-8 chunk",
            ));
        }
    };
    if end == 0 && !bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid UTF-8 chunk",
        ));
    }
    bytes.truncate(end);
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Chunk contains NUL",
        ));
    }
    Ok(Window {
        start,
        end: start + end as u64,
        text: String::from_utf8(bytes).map_err(io::Error::other)?,
    })
}
impl LargeFile {
    pub fn open(root: &Path, path: &Path) -> io::Result<Self> {
        let (root, path) = crate::document::checked_path(root, path)?;
        let size = fs::metadata(&path)?.len();
        if size > MAX_FILE {
            return Err(io::Error::other("Choose a UTF-8 file under 128 MiB"));
        }
        let (snapshot, mut out) = crate::private_temp(&std::env::temp_dir())?;
        let result = (|| -> io::Result<Self> {
            let mut source = File::open(&path)?;
            io::copy(&mut Read::by_ref(&mut source).take(MAX_FILE + 1), &mut out)?;
            out.sync_all()?;
            if out.metadata()?.len() != size || !equal_files(&path, &snapshot)? {
                return Err(io::Error::other("File changed while opening"));
            }
            let first = window_at(&snapshot, size, 0)?;
            Ok(Self {
                root,
                path,
                snapshot: snapshot.clone(),
                size,
                window: first,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(snapshot);
        }
        result
    }
    pub fn window(&self) -> &Window {
        &self.window
    }
    pub fn next_window(&mut self) -> io::Result<bool> {
        crate::policy::check(&self.root, crate::policy::Action::EditorRead)?;
        if self.window.end == self.size {
            return Ok(false);
        }
        self.window = window_at(&self.snapshot, self.size, self.window.end)?;
        Ok(true)
    }
    pub fn previous(&mut self) -> io::Result<bool> {
        crate::policy::check(&self.root, crate::policy::Action::EditorRead)?;
        if self.window.start == 0 {
            return Ok(false);
        }
        let end = self.window.start;
        let start = end.saturating_sub(CHUNK as u64);
        let mut source = File::open(&self.snapshot)?;
        source.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0; (end - start) as usize];
        source.read_exact(&mut bytes)?;
        let skip = (0..4)
            .find(|n| *n <= bytes.len() && std::str::from_utf8(&bytes[*n..]).is_ok())
            .ok_or_else(|| io::Error::other("Invalid UTF-8 boundary"))?;
        self.window = Window {
            start: start + skip as u64,
            end,
            text: String::from_utf8(bytes[skip..].to_vec()).map_err(io::Error::other)?,
        };
        Ok(true)
    }
    pub fn replace_chunk(&mut self, expected: &str, replacement: &str) -> io::Result<SaveOutcome> {
        if expected != self.window.text {
            return Err(io::Error::other("Chunk changed since preview"));
        }
        if replacement.contains('\0') {
            return Err(io::Error::other("Chunk contains NUL"));
        }
        if replacement.len() > self.window.text.len() + CHUNK {
            return Err(io::Error::other(
                "Replacement may add at most 64 KiB to this window",
            ));
        }
        let new_size = self.size - (self.window.end - self.window.start) + replacement.len() as u64;
        if new_size > MAX_FILE {
            return Err(io::Error::other("Result exceeds 128 MiB limit"));
        }
        crate::policy::check(&self.root, crate::policy::Action::EditorRead)?;
        crate::policy::check(&self.root, crate::policy::Action::EditorWrite)?;
        let metadata = fs::metadata(&self.path)?;
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt;
            if metadata.st_flags()
                & (libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND)
                != 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Locked or append-only file cannot be replaced",
                ));
            }
        }
        if metadata.permissions().readonly() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Read-only file cannot be replaced",
            ));
        }
        #[cfg(unix)]
        {
            if unsupported_metadata(&self.path, &metadata)? {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Linked or attributed file cannot be replaced",
                ));
            }
        }
        if !equal_files(&self.path, &self.snapshot)? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "File changed outside the editor",
            ));
        }
        let parent = self.path.parent().unwrap();
        let (temp, mut out) = crate::private_temp(parent)?;
        let result = (|| -> io::Result<()> {
            out.set_permissions(fs::metadata(&self.path)?.permissions())?;
            #[cfg(target_os = "macos")]
            preserve_metadata(&File::open(&self.path)?, &out)?;
            #[cfg(target_os = "linux")]
            preserve_linux_metadata(&File::open(&self.path)?, &out)?;
            let mut source = File::open(&self.snapshot)?;
            io::copy(
                &mut Read::by_ref(&mut source).take(self.window.start),
                &mut out,
            )?;
            out.write_all(replacement.as_bytes())?;
            source.seek(SeekFrom::Start(self.window.end))?;
            io::copy(&mut source, &mut out)?;
            out.sync_all()?;
            if !equal_files(&self.path, &self.snapshot)? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "File changed outside the editor",
                ));
            }
            #[cfg(unix)]
            if unsupported_metadata(&self.path, &fs::metadata(&self.path)?)? {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "File metadata changed",
                ));
            }
            let (_, checked) = crate::document::checked_path(&self.root, &self.path)?;
            crate::policy::check(&self.root, crate::policy::Action::EditorWrite)?;
            fs::rename(&temp, checked)
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
        match Self::open(&self.root, &self.path) {
            Ok(fresh) => {
                *self = fresh;
                Ok(SaveOutcome::Ready)
            }
            Err(error) => Ok(SaveOutcome::SavedNeedsReload(error.to_string())),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_windows_and_stale_replacement() {
        let root = std::env::temp_dir().join(format!(
            "kw-large-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("large.rs");
        fs::write(&path, format!("{}🦀", "a".repeat(2 * 1024 * 1024 - 3))).unwrap();
        let mut file = LargeFile::open(&root, &path).unwrap();
        assert!(file.window().text.len() <= CHUNK);
        let original = file.window().text.clone();
        assert!(file.next_window().unwrap());
        assert!(file.previous().unwrap());
        assert_eq!(file.window().text, original);
        let mut edited = File::options().write(true).open(&path).unwrap();
        edited.write_all(b"z").unwrap();
        drop(edited);
        assert_eq!(
            file.replace_chunk(&original, "new").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&path).unwrap()[0], b'z');
        drop(file);
        let mut fresh = LargeFile::open(&root, &path).unwrap();
        #[cfg(target_os = "macos")]
        let original_attributes = {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            let count = unsafe { libc::listxattr(name.as_ptr(), std::ptr::null_mut(), 0, 0) };
            let mut buffer = vec![0u8; count as usize];
            let filled = unsafe {
                libc::listxattr(name.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len(), 0)
            };
            assert_eq!(filled, count);
            buffer
        };
        let expected = fresh.window().text.clone();
        fresh.replace_chunk(&expected, "changed").unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"changed"));
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            let mut buffer = vec![0u8; original_attributes.len()];
            let filled = unsafe {
                libc::listxattr(name.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len(), 0)
            };
            assert_eq!(filled as usize, original_attributes.len());
            assert_eq!(buffer, original_attributes);
        }
        assert!(fresh.window().text.starts_with("changed"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn invalid_utf8_is_rejected_without_truncating_to_a_false_chunk() {
        let root = std::env::temp_dir().join(format!(
            "kw-large-invalid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("bad.rs");
        fs::write(&path, [b'a', 0xff, b'b']).unwrap();
        assert_eq!(
            window_at(&path, 3, 0).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn replacement_refuses_growth_past_file_limit_before_writing() {
        let mut file = LargeFile {
            root: PathBuf::new(),
            path: PathBuf::new(),
            snapshot: PathBuf::new(),
            size: MAX_FILE,
            window: Window {
                start: 0,
                end: 0,
                text: String::new(),
            },
        };
        assert!(
            file.replace_chunk("", "x")
                .unwrap_err()
                .to_string()
                .contains("128 MiB")
        );
    }
    #[test]
    fn readonly_hardlink_and_nul_are_not_silently_replaced() {
        let root = std::env::temp_dir().join(format!(
            "kw-large-policy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("a.rs");
        fs::write(&path, "source").unwrap();
        let mut file = LargeFile::open(&root, &path).unwrap();
        let original_permissions = fs::metadata(&path).unwrap().permissions();
        let mut permissions = original_permissions.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(
            file.replace_chunk("source", "changed").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&path, original_permissions).unwrap();
        #[cfg(unix)]
        {
            let alias = root.join("alias.rs");
            fs::hard_link(&path, &alias).unwrap();
            assert_eq!(
                file.replace_chunk("source", "changed").unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            fs::remove_file(alias).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "source");
        drop(file);
        fs::write(&path, "a\0b").unwrap();
        assert!(LargeFile::open(&root, &path).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
