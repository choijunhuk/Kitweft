pub mod adapters;
pub mod author;
pub mod background;
pub mod catalog;
pub mod codex;
pub mod codex_transport;
pub mod document;
pub mod git;
pub mod git_actions;
pub mod harness;
pub mod large_file;
pub mod layout;
pub mod lsp;
pub mod policy;
pub mod profiles;
pub mod project;
pub mod remote;
pub mod resources;
pub mod rope;
pub mod session;
pub mod tab_restore;
pub mod terminal;
pub mod transcript;

pub mod backups;
#[cfg(windows)]
mod conpty;
pub mod debugger;
pub mod environment;
pub mod extensions;
pub mod git_ops;
pub mod history;
pub mod inline;
pub mod integrate;
pub mod inventory;
pub mod memory;
pub mod mission;
pub mod monitor;
mod ollama;
pub mod other_models;
pub mod search;
pub mod search_index;
pub mod secure_service;
pub mod shared;
pub mod ssh;
pub mod triggers;
pub mod updates;
pub mod usage;
pub mod vault;
#[cfg(any(windows, test))]
mod windows_cmd;
pub mod workflow;
pub mod worktrees;

/// Git for Windows and certutil do not reliably accept Rust's canonical `\\?\` path spelling.
pub(crate) fn native_tool_path(path: &std::path::Path) -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(text) = path.to_str() {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}").into();
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1..3) == Some(b":\\")
            && rest.as_bytes()[0].is_ascii_alphabetic()
        {
            return rest.into();
        }
    }
    path.to_path_buf()
}

#[cfg(all(test, windows))]
#[test]
fn native_tool_path_removes_verbatim_prefix() {
    use std::path::Path;
    assert_eq!(
        native_tool_path(Path::new(r"\\?\C:\work tree")),
        Path::new(r"C:\work tree")
    );
    assert_eq!(
        native_tool_path(Path::new(r"\\?\UNC\server\share")),
        Path::new(r"\\server\share")
    );
}

fn private_temp(parent: &std::path::Path) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    use std::{
        fs::OpenOptions,
        io,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..8 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = parent.join(format!(
            ".kitweft-write-{}-{stamp}-{n}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Could not create private snapshot"))
}

fn settings_lock(file: std::fs::File) -> std::io::Result<std::fs::File> {
    lock_with_timeout(file, std::time::Duration::from_millis(350))
}

fn lock_with_timeout(
    file: std::fs::File,
    timeout: std::time::Duration,
) -> std::io::Result<std::fs::File> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(8))
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub mod ide_bridge;
pub mod service_chain;
pub mod supervisor;
pub mod syntax;
pub mod theme;
pub mod usage_history;
