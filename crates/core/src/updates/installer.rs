//! Local preview installation. Only approved, fixed archive members are copied.
use super::*;
use serde_json::{Value, json};
use std::{
    io::Read,
    process::Stdio,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX: u64 = 2 * 1024 * 1024 * 1024;
#[cfg(target_os = "macos")]
const FILES: &[&str] = &[
    "Kitweft.app/Contents/MacOS/Kitweft",
    "Kitweft.app/Contents/MacOS/kitweft-supervise",
    "Kitweft.app/Contents/Info.plist",
    "Kitweft.app/Contents/_CodeSignature/CodeResources",
];
#[cfg(target_os = "linux")]
const FILES: &[&str] = &[
    "Kitweft/kitweft-desktop",
    "Kitweft/kitweft-supervise",
    "Kitweft/README.txt",
];
#[cfg(windows)]
const FILES: &[&str] = &["Kitweft.exe", "kitweft-supervise.exe", "README.txt"];

fn require(ok: bool, msg: &str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(msg.to_owned()))
    }
}
fn stamp() -> io::Result<String> {
    Ok(format!(
        "{:032x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ))
}
fn folder(path: &Path) -> io::Result<()> {
    require(
        path.symlink_metadata()?.is_dir() && path.canonicalize()? == path,
        "Expected a real installation directory",
    )
}
fn validate_names(list: &str) -> io::Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for name in list.lines() {
        require(
            safe_entry(name) && seen.len() < 64 && seen.insert(name),
            "Unexpected or duplicate archive entry",
        )?;
        if name.ends_with('/') && FILES.iter().any(|f| f.starts_with(name)) {
            continue;
        }
        if cfg!(target_os = "macos") && name.rsplit('/').next().is_some_and(|n| n.starts_with("._"))
        {
            continue;
        }
        require(FILES.contains(&name), "Unexpected archive member")?;
    }
    require(FILES.iter().all(|f| seen.contains(f)), "Incomplete package")
}

fn extract(archive: &Path, name: &str, destination: &Path, budget: &mut u64) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent"))?;
    fs::create_dir_all(parent)?;
    let mut file = fs::File::create_new(destination)?;
    #[cfg(windows)]
    let binary = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Missing SystemRoot"))?,
    )
    .join("System32/tar.exe");
    #[cfg(not(windows))]
    let binary = PathBuf::from("/usr/bin/tar");
    require(binary.is_absolute(), "Invalid archive program")?;
    #[cfg(windows)]
    let native = crate::native_tool_path(archive);
    #[cfg(windows)]
    let archive = native.as_path();
    // Stream to a newly created file. tar never decides where to write or creates links.
    let mut child = Command::new(binary)
        .arg("-xOf")
        .arg(archive)
        .arg(name)
        .env_remove("TAR_OPTIONS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped output");
    let limit = *budget;
    let reader = std::thread::spawn(move || {
        let n = io::copy(&mut stdout.take(limit + 1), &mut file)?;
        file.sync_all()?;
        Ok::<_, io::Error>(n)
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let n = reader
        .join()
        .map_err(|_| io::Error::other("Archive read interrupted"))??;
    require(
        success && n > 0 && n <= limit,
        "Archive extraction failed or exceeded size limit",
    )?;
    *budget -= n;
    Ok(())
}

fn binary(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let s = path
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid path"))?;
        output("lipo", &[s, "-verify_arch", "arm64", "x86_64"])?;
        output(
            "codesign",
            &["--verify", "--strict", "--all-architectures", s],
        )?;
    }
    #[cfg(target_os = "linux")]
    elf(&mut fs::File::open(path)?, cfg!(target_arch = "aarch64"))?;
    #[cfg(windows)]
    pe(&mut fs::File::open(path)?, cfg!(target_arch = "aarch64"))?;
    Ok(())
}

pub fn elf(input: &mut impl Read, arm: bool) -> io::Result<()> {
    let mut header = [0; 20];
    input.read_exact(&mut header)?;
    require(
        &header[..6] == b"\x7fELF\x02\x01" && header[18..] == [if arm { 183 } else { 62 }, 0],
        "Wrong ELF target",
    )
}
pub fn pe(input: &mut (impl Read + std::io::Seek), arm: bool) -> io::Result<()> {
    let mut header = [0; 64];
    input.read_exact(&mut header)?;
    require(&header[..2] == b"MZ", "Invalid PE header")?;
    let offset = u32::from_le_bytes(header[60..].try_into().unwrap());
    require(offset >= 64, "Invalid PE offset")?;
    input.seek(io::SeekFrom::Start(offset.into()))?;
    let mut bytes = [0; 6];
    input.read_exact(&mut bytes)?;
    require(
        &bytes[..4] == b"PE\0\0"
            && u16::from_le_bytes([bytes[4], bytes[5]]) == if arm { 0xaa64 } else { 0x8664 },
        "Wrong PE target",
    )
}

fn hashes(dir: &Path) -> io::Result<Value> {
    folder(dir)?;
    let mut queue = vec![dir.to_path_buf()];
    while let Some(parent) = queue.pop() {
        for item in fs::read_dir(parent)? {
            let item = item?;
            let path = item.path();
            let rel = path.strip_prefix(dir).map_err(io::Error::other)?;
            if item.file_type()?.is_dir() && FILES.iter().any(|f| Path::new(f).starts_with(rel)) {
                folder(&path)?;
                queue.push(path);
            } else {
                require(
                    item.file_type()?.is_file()
                        && (rel == Path::new("receipt.json")
                            || FILES.iter().any(|f| Path::new(f) == rel)),
                    "Unknown or linked installation entry",
                )?;
            }
        }
    }
    let mut hashes = json!({});
    for (i, &name) in FILES.iter().enumerate() {
        let path = dir.join(name);
        let meta = path.symlink_metadata()?;
        require(
            meta.is_file() && meta.len() > 0 && meta.len() <= MAX,
            "Invalid installed file",
        )?;
        if i < 2 {
            binary(&path)?;
        }
        hashes[name] = json!(digest(&path)?);
    }
    #[cfg(target_os = "macos")]
    output(
        "codesign",
        &[
            "--verify",
            "--strict",
            "--all-architectures",
            dir.join("Kitweft.app")
                .to_str()
                .ok_or_else(|| io::Error::other("Invalid path"))?,
        ],
    )?;
    Ok(hashes)
}
fn verify(dir: &Path) -> io::Result<()> {
    let files = hashes(dir)?;
    let receipt = dir.join("receipt.json");
    require(receipt.symlink_metadata()?.len() < 4096, "Invalid receipt")?;
    let data: Value = serde_json::from_slice(&fs::read(receipt)?)?;
    require(
        data["package"] == expected_name()? && data["files"] == files,
        "Installation changed since verification",
    )
}

fn switch(prefix: &Path, incoming: Option<&Path>) -> io::Result<Option<PathBuf>> {
    if let Some(dir) = incoming {
        verify(dir)?;
    }
    activate(prefix, incoming, verify)
}
fn activate(
    prefix: &Path,
    incoming: Option<&Path>,
    validate: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<Option<PathBuf>> {
    let current = prefix.join("current");
    let previous = prefix.join(format!("saved-{}", stamp()?));
    let moved = match current.symlink_metadata() {
        Ok(_) => {
            validate(&current)?;
            require(!previous.try_exists()?, "Backup already exists")?;
            fs::rename(&current, &previous)?;
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && incoming.is_some() => false,
        Err(e) => return Err(e),
    };
    if let Some(dir) = incoming
        && let Err(e) = fs::rename(dir, &current)
    {
        if moved {
            fs::rename(&previous, &current).map_err(|restore| {
                io::Error::other(format!(
                    "Switch failed ({e}). Recover from {}: {restore}",
                    previous.display()
                ))
            })?;
        }
        return Err(e);
    }
    Ok(moved.then_some(previous))
}

pub enum Action<'a> {
    Install(&'a Path, &'a str),
    Rollback(&'a str),
    Verify,
    Uninstall,
}
fn saved_id(id: &str) -> bool {
    id.strip_prefix("saved-")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCopy {
    path: PathBuf,
    pub saved_utc: String,
    pub archive_sha256: String,
    receipt: Vec<u8>,
}

impl SavedCopy {
    pub fn review(&self, prefix: &Path) -> io::Result<LocalReview> {
        let plan = LocalReview::rollback(prefix, &self.path)?;
        require(
            read_receipt(&self.path)? == self.receipt,
            "Saved copy changed. Refresh the list.",
        )?;
        Ok(plan)
    }
}

fn read_receipt(dir: &Path) -> io::Result<Vec<u8>> {
    let receipt = dir.join("receipt.json");
    let meta = receipt.symlink_metadata()?;
    require(
        meta.is_file() && meta.len() < 4096,
        "Invalid installation receipt",
    )?;
    let mut bytes = Vec::new();
    fs::File::open(receipt)?
        .take(4096)
        .read_to_end(&mut bytes)?;
    require(bytes.len() < 4096, "Oversized receipt")?;
    Ok(bytes)
}

fn archive_hash(receipt: &[u8]) -> io::Result<String> {
    let value: Value = serde_json::from_slice(receipt)?;
    require(value["package"] == expected_name()?, "Unexpected package")?;
    value["sha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Invalid archive digest"))
}

/// Only list candidate copies. Full executable verification happens on review and activation.
pub fn saved_copies(prefix: &Path) -> io::Result<Vec<SavedCopy>> {
    if !prefix.try_exists()? {
        return Ok(Vec::new());
    }
    folder(prefix)?;
    let db = crate::usage::Ledger::open_database(Path::new(":memory:"))?;
    let mut copies = Vec::new();
    for entry in fs::read_dir(prefix)? {
        let item = entry?;
        let name = item.file_name();
        let Some(id) = name.to_str().filter(|n| saved_id(n)) else {
            continue;
        };
        if !item.file_type()?.is_dir() {
            continue;
        }
        let nanos = u128::from_str_radix(&id[6..], 16).map_err(io::Error::other)?;
        let Ok(seconds) = i64::try_from(nanos / 1_000_000_000) else {
            continue;
        };
        let Ok(receipt) = read_receipt(&item.path()) else {
            continue;
        };
        let Ok(archive_sha256) = archive_hash(&receipt) else {
            continue;
        };
        let stamp = db.query(
            "SELECT strftime('%Y%m%d',?1,'unixepoch'),strftime('%H%M%S',?1,'unixepoch')",
            &[seconds],
        )?;
        let [date, time] = stamp[..] else { continue };
        if date == 0 {
            continue;
        }
        let saved_utc = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            date / 10000,
            date / 100 % 100,
            date % 100,
            time / 10000,
            time / 100 % 100,
            time % 100
        );
        copies.push(SavedCopy {
            path: item.path(),
            receipt,
            saved_utc,
            archive_sha256,
        });
    }
    copies.sort_unstable_by(|a, b| b.path.cmp(&a.path));
    Ok(copies)
}

#[derive(Debug, PartialEq, Eq)]
pub struct LocalReview {
    prefix: PathBuf,
    current: Option<String>,
    source: PathBuf,
    sha256: String,
    rollback: Option<String>,
}

fn current_receipt(prefix: &Path) -> io::Result<Option<String>> {
    let dir = prefix.join("current");
    match dir.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(_) => {
            verify(&dir)?;
            digest(&dir.join("receipt.json")).map(Some)
        }
    }
}

impl LocalReview {
    pub fn install(prefix: &Path, archive: &Path, channel: Channel) -> io::Result<Self> {
        let preview = inspect(archive, channel)?;
        Self::review(prefix, preview.archive, preview.sha256, None)
    }

    pub fn rollback(prefix: &Path, saved: &Path) -> io::Result<Self> {
        let id = saved
            .file_name()
            .and_then(|v| v.to_str())
            .filter(|id| saved_id(id))
            .ok_or_else(|| io::Error::other("Choose a saved version directory"))?;
        require(
            !saved.is_symlink() && saved.canonicalize()? == prefix.join(id),
            "Select a saved version in the installation folder",
        )?;
        verify(&prefix.join(id))?;
        let hash = digest(&prefix.join(id).join("receipt.json"))?;
        Self::review(prefix, prefix.join(id), hash, Some(id.to_owned()))
    }

    fn review(
        prefix: &Path,
        source: PathBuf,
        sha256: String,
        rollback: Option<String>,
    ) -> io::Result<Self> {
        require(
            prefix.is_absolute()
                && prefix
                    .parent()
                    .is_some_and(|p| p.canonicalize().is_ok_and(|c| c == p)),
            "Choose a canonical installation parent",
        )?;
        require(
            !prefix.is_symlink() && !std::env::current_exe()?.canonicalize()?.starts_with(prefix),
            "Run the portable copy outside the installation folder to change versions",
        )?;
        Ok(Self {
            prefix: prefix.into(),
            current: current_receipt(prefix)?,
            source,
            sha256,
            rollback,
        })
    }

    pub fn source(&self) -> &Path {
        &self.source
    }
    pub fn prefix(&self) -> &Path {
        &self.prefix
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn is_rollback(&self) -> bool {
        self.rollback.is_some()
    }
    pub fn replaces_current(&self) -> bool {
        self.current.is_some()
    }

    pub fn confirm(self) -> io::Result<Option<PathBuf>> {
        let action = match &self.rollback {
            Some(id) => Action::Rollback(id),
            None => Action::Install(&self.source, &self.sha256),
        };
        apply_checked(&self.prefix, action, Some(&self))
    }
}

pub fn apply(prefix: &Path, action: Action<'_>) -> io::Result<Option<PathBuf>> {
    apply_checked(prefix, action, None)
}

fn apply_checked(
    prefix: &Path,
    action: Action<'_>,
    review: Option<&LocalReview>,
) -> io::Result<Option<PathBuf>> {
    require(
        prefix.is_absolute() && !prefix.is_symlink(),
        "Choose an absolute private folder",
    )?;
    if matches!(action, Action::Install(..)) {
        fs::create_dir_all(prefix)?;
    }
    let prefix = prefix.canonicalize()?;
    folder(&prefix)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = prefix.metadata()?;
        // SAFETY: getuid has no preconditions and only returns the current UID.
        require(
            meta.uid() == unsafe { libc::getuid() } && meta.mode() & 0o022 == 0,
            "Use a private user-owned folder",
        )?;
    }
    let lock = prefix.join(".install-lock");
    fs::create_dir(&lock)?;
    let result = (|| {
        if let Some(review) = review {
            require(
                prefix == review.prefix && current_receipt(&prefix)? == review.current,
                "Installation changed. Review again.",
            )?;
            if review.is_rollback() {
                folder(&review.source)?;
                require(
                    digest(&review.source.join("receipt.json"))? == review.sha256,
                    "Saved version changed. Review again.",
                )?;
            }
        }
        match action {
            Action::Verify => verify(&prefix.join("current")).map(|()| None),
            Action::Uninstall => switch(&prefix, None),
            Action::Rollback(id) => {
                require(saved_id(id), "Invalid saved ID")?;
                switch(&prefix, Some(&prefix.join(id)))
            }
            Action::Install(archive, expected) => {
                let name = expected_name()?;
                require(
                    archive.file_name().and_then(|n| n.to_str()) == Some(name)
                        && expected.len() == 64
                        && expected.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Wrong archive name or digest",
                )?;
                let meta = archive.symlink_metadata()?;
                require(meta.is_file() && meta.len() <= MAX, "Invalid local archive")?;
                let stage = prefix.join(format!(".stage-{}", stamp()?));
                fs::create_dir(&stage)?;
                let result = (|| {
                    let local = stage.join(name);
                    let mut copy = fs::File::create_new(&local)?;
                    let bytes = io::copy(&mut fs::File::open(archive)?.take(MAX + 1), &mut copy)?;
                    drop(copy);
                    require(
                        bytes == meta.len() && digest(&local)?.eq_ignore_ascii_case(expected),
                        "Archive checksum mismatch",
                    )?;
                    #[cfg(windows)]
                    let native = crate::native_tool_path(&local);
                    #[cfg(windows)]
                    let listing_archive = native.as_path();
                    #[cfg(not(windows))]
                    let listing_archive = local.as_path();
                    let path = listing_archive
                        .to_str()
                        .ok_or_else(|| io::Error::other("Invalid archive path"))?;
                    let program = if cfg!(windows) { "tar.exe" } else { "tar" };
                    validate_names(&output(program, &["-tf", path])?)?;
                    let payload = stage.join("payload");
                    fs::create_dir(&payload)?;
                    let mut budget = MAX;
                    for (i, &file) in FILES.iter().enumerate() {
                        let dest = payload.join(file);
                        extract(&local, file, &dest, &mut budget)?;
                        #[cfg(unix)]
                        if i < 2 {
                            use std::os::unix::fs::PermissionsExt;
                            fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
                        }
                        #[cfg(windows)]
                        let _ = i;
                    }
                    let receipt = json!({"package":name,"sha256":expected.to_ascii_lowercase(),"files":hashes(&payload)?});
                    fs::write(payload.join("receipt.json"), serde_json::to_vec(&receipt)?)?;
                    switch(&prefix, Some(&payload))
                })();
                let _ = fs::remove_dir_all(stage);
                result
            }
        }
    })();
    let cleanup = fs::remove_dir(lock);
    result.and_then(|value| cleanup.map(|_| value))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_list_orders_receipts_and_ignores_unrelated_entries() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-saved-{}", stamp().unwrap()));
        assert!(saved_copies(&root).unwrap().is_empty());
        fs::create_dir(&root).unwrap();
        for seconds in [1u128, 86401] {
            let dir = root.join(format!("saved-{:032x}", seconds * 1_000_000_000));
            fs::create_dir(&dir).unwrap();
            fs::write(
                dir.join("receipt.json"),
                json!({"package":expected_name().unwrap(),"sha256":"a".repeat(64)}).to_string(),
            )
            .unwrap();
        }
        fs::create_dir(root.join("current")).unwrap();
        fs::create_dir(root.join("saved-broken")).unwrap();
        fs::create_dir(root.join(format!("saved-{:032x}", 7))).unwrap();
        let rows = saved_copies(&root).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].saved_utc, "1970-01-02 00:00:01 UTC");
        assert!(rows[0].review(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn architecture_is_verified_even_for_non_native_packages() {
        for arm in [true, false] {
            let mut unix = [0; 20];
            unix[..6].copy_from_slice(b"\x7fELF\x02\x01");
            unix[18] = if arm { 183 } else { 62 };
            assert!(elf(&mut &unix[..], arm).is_ok());
            assert!(elf(&mut &unix[..], !arm).is_err());
            let mut win = [0; 70];
            win[..2].copy_from_slice(b"MZ");
            win[60] = 64;
            win[64..68].copy_from_slice(b"PE\0\0");
            win[68..].copy_from_slice(&if arm { 0xaa64_u16 } else { 0x8664 }.to_le_bytes());
            assert!(pe(&mut io::Cursor::new(win), arm).is_ok());
            assert!(pe(&mut io::Cursor::new(win), !arm).is_err());
        }
    }
    #[test]
    fn failed_switch_restores_old_folder_and_refuses_unknown_files() {
        let root = std::env::temp_dir().join(format!("kw-install-{}", stamp().unwrap()));
        let active = root.join("current");
        fs::create_dir_all(&active).unwrap();
        fs::write(active.join("user-note"), b"keep").unwrap();
        assert!(apply(&root, Action::Verify).is_err());
        assert!(switch(&root, None).is_err());
        assert!(activate(&root, Some(&root.join("missing")), |_| Ok(())).is_err());
        assert_eq!(fs::read(active.join("user-note")).unwrap(), b"keep");
        assert!(apply(&root, Action::Rollback("../outside")).is_err());
        assert!(!root.join(".install-lock").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn package_members_are_complete_and_unique() {
        let names = FILES.join("\n");
        validate_names(&names).unwrap();
        for bad in [
            format!("{names}\n../outside"),
            format!("{names}\n{}", FILES[0]),
            FILES[0].to_string(),
        ] {
            assert!(validate_names(&bad).is_err());
        }
    }
}
