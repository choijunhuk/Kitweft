//! Read-only verification of a user-selected local preview package.
pub mod catalog;
pub mod download;
pub mod installer;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Stable,
    Beta,
    Nightly,
}
impl Channel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Nightly => "nightly",
        }
    }
}
#[derive(Debug)]
pub struct Preview {
    pub archive: PathBuf,
    pub channel: Channel,
    pub sha256: String,
    pub entries: usize,
}

fn expected_name() -> io::Result<&'static str> {
    package_name(std::env::consts::OS, std::env::consts::ARCH)
}
fn package_name(os: &str, arch: &str) -> io::Result<&'static str> {
    match (os, arch) {
        ("macos", "aarch64" | "x86_64") => Ok("Kitweft-macos-universal-preview.zip"),
        ("linux", "x86_64") => Ok("Kitweft-linux-x86_64-preview.tar.gz"),
        ("linux", "aarch64") => Ok("Kitweft-linux-aarch64-preview.tar.gz"),
        ("windows", "x86_64") => Ok("Kitweft-windows-x64-preview.zip"),
        ("windows", "aarch64") => Ok("Kitweft-windows-arm64-preview.zip"),
        _ => Err(io::Error::other(
            "This OS and processor have no preview package",
        )),
    }
}
fn output(program: &str, args: &[&str]) -> io::Result<String> {
    use std::io::Read;
    use std::process::Stdio;
    #[cfg(windows)]
    let binary = PathBuf::from(
        std::env::var_os("SystemRoot")
            .ok_or_else(|| io::Error::other("System folder not available"))?,
    )
    .join("System32")
    .join(program);
    #[cfg(not(windows))]
    let binary = Path::new("/usr/bin").join(program);
    if !binary.is_absolute() {
        return Err(io::Error::other("Expected an absolute verifier path"));
    }
    let mut child = Command::new(binary)
        .args(args)
        .env_remove("TAR_OPTIONS")
        .env_remove("UNZIP")
        .env_remove("UNZIPOPT")
        .env_remove("ZIPINFO")
        .env_remove("ZIPINFOOPT")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut reader = child.stdout.take().expect("piped output");
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = reader
            .by_ref()
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = send.send(result);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let output = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                break recv
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .map_err(|_| io::ErrorKind::TimedOut)??;
            }
            Ok(Some(_)) => return Err(io::Error::other("Archive verification tool failed")),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::TimedOut.into()));
            }
        }
    };
    if output.len() > 1024 * 1024 {
        return Err(io::Error::other("Archive verification tool failed"));
    }
    String::from_utf8(output).map_err(io::Error::other)
}
pub fn digest(path: &Path) -> io::Result<String> {
    #[cfg(windows)]
    return windows_digest(path);
    #[cfg(not(windows))]
    {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("Archive path must be UTF-8"))?;
        #[cfg(target_os = "macos")]
        let output = output("/usr/bin/shasum", &["-a", "256", path])?;
        #[cfg(target_os = "linux")]
        let output = output("sha256sum", &["--", path])?;
        let hash = output
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_start_matches('\\');
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::other("SHA-256 output invalid"));
        }
        Ok(hash.to_ascii_lowercase())
    }
}
#[cfg(windows)]
fn windows_digest(path: &Path) -> io::Result<String> {
    use std::io::Read;
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
        BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
    };

    let mut file = fs::File::open(path)?;
    let mut algorithm = std::ptr::null_mut();
    let mut hash = std::ptr::null_mut();
    let check = |status| {
        if status < 0 {
            Err(io::Error::other(format!(
                "Windows SHA-256 failed: {status:#x}"
            )))
        } else {
            Ok(())
        }
    };
    let result = (|| {
        check(unsafe {
            BCryptOpenAlgorithmProvider(
                &mut algorithm,
                BCRYPT_SHA256_ALGORITHM,
                std::ptr::null(),
                0,
            )
        })?;
        check(unsafe {
            BCryptCreateHash(
                algorithm,
                &mut hash,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                0,
                0,
            )
        })?;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            check(unsafe { BCryptHashData(hash, buffer.as_mut_ptr(), count as u32, 0) })?;
        }
        let mut bytes = [0u8; 32];
        check(unsafe { BCryptFinishHash(hash, bytes.as_mut_ptr(), bytes.len() as u32, 0) })?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    })();
    if !hash.is_null() {
        unsafe { BCryptDestroyHash(hash) };
    }
    if !algorithm.is_null() {
        unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
    }
    result
}
fn safe_entry(name: &str) -> bool {
    let name = name.trim_end_matches('/');
    !name.is_empty()
        && !name.contains('\\')
        && !name.contains(':')
        && !name.chars().any(char::is_control)
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
pub fn inspect(archive: &Path, channel: Channel) -> io::Result<Preview> {
    if !archive.is_absolute() {
        return Err(io::Error::other("Choose an absolute archive path"));
    }
    let name = expected_name()?;
    if archive.file_name().and_then(|value| value.to_str()) != Some(name) {
        return Err(io::Error::other(
            "Archive does not match this OS and processor",
        ));
    }
    let expected = checksum(archive, name)?;
    inspect_checked(archive, channel, &expected)
}

fn checksum(archive: &Path, name: &str) -> io::Result<String> {
    let sidecar = archive.with_file_name(format!("{name}.sha256"));
    let info = sidecar.symlink_metadata()?;
    if !info.is_file() || info.len() > 256 {
        return Err(io::Error::other("Invalid checksum file"));
    }
    let text = fs::read_to_string(sidecar)?;
    let mut parts = text.split_whitespace();
    let expected = parts.next().unwrap_or_default();
    if expected.len() != 64
        || !expected.bytes().all(|byte| byte.is_ascii_hexdigit())
        || parts.next().map(|value| value.trim_start_matches('*')) != Some(name)
        || parts.next().is_some()
    {
        return Err(io::Error::other("Invalid checksum file"));
    }
    Ok(expected.to_owned())
}

fn inspect_checked(archive: &Path, channel: Channel, expected: &str) -> io::Result<Preview> {
    inspect_package(
        archive,
        channel,
        expected,
        expected_name()?,
        std::env::consts::OS,
    )
}
fn inspect_package(
    archive: &Path,
    channel: Channel,
    expected: &str,
    name: &str,
    platform: &str,
) -> io::Result<Preview> {
    let meta = archive.symlink_metadata()?;
    if !archive.is_absolute()
        || archive.file_name().and_then(|n| n.to_str()) != Some(name)
        || !meta.is_file()
        || meta.len() == 0
        || meta.len() > 2 * 1024 * 1024 * 1024
    {
        return Err(io::Error::other("Invalid archive for this system"));
    }
    let actual = digest(archive)?;
    if !expected.eq_ignore_ascii_case(&actual) {
        return Err(io::Error::other("Archive SHA-256 mismatch"));
    }
    #[cfg(windows)]
    let native = crate::native_tool_path(archive);
    #[cfg(windows)]
    let listing_archive = native.as_path();
    #[cfg(not(windows))]
    let listing_archive = archive;
    let path = listing_archive
        .to_str()
        .ok_or_else(|| io::Error::other("Archive path must be UTF-8"))?;
    let listing = if name.ends_with(".zip") {
        #[cfg(windows)]
        {
            output("tar.exe", &["-tf", path])?
        }
        #[cfg(not(windows))]
        {
            output("unzip", &["-Z", "-1", path])?
        }
    } else {
        output("tar", &["-tzf", path])?
    };
    let names = listing.lines().collect::<Vec<_>>();
    if names.is_empty() || names.len() > 10_000 || !names.iter().all(|entry| safe_entry(entry)) {
        return Err(io::Error::other("Unsafe or empty archive entries"));
    }
    let required = if platform == "macos" {
        [
            "Kitweft.app/Contents/MacOS/Kitweft",
            "Kitweft.app/Contents/MacOS/kitweft-supervise",
        ]
    } else if platform == "windows" {
        ["Kitweft.exe", "kitweft-supervise.exe"]
    } else {
        ["Kitweft/kitweft-desktop", "Kitweft/kitweft-supervise"]
    };
    if required
        .iter()
        .any(|required| names.iter().filter(|n| *n == required).count() != 1)
    {
        return Err(io::Error::other(
            "Missing or duplicate Kitweft application entry",
        ));
    }
    let after = archive.symlink_metadata()?;
    if !after.is_file() || after.len() != meta.len() || after.modified()? != meta.modified()? {
        return Err(io::Error::other("Archive changed while verifying"));
    }
    Ok(Preview {
        archive: archive.to_owned(),
        channel,
        sha256: actual,
        entries: names.len(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn digest_handles_empty_and_spaced_windows_paths() {
        let dir = std::env::temp_dir().join(format!("kw hash {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("empty file.txt");
        fs::write(&file, []).unwrap();
        assert_eq!(
            digest(&file).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        fs::write(&file, b"abc").unwrap();
        assert_eq!(
            digest(&file.canonicalize().unwrap()).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn traversal_and_wrong_arch_are_rejected_before_tools() {
        assert!(!safe_entry("../escape"));
        assert!(!safe_entry("/root"));
        assert!(!safe_entry("C:\\escape"));
        assert!(!safe_entry("Kitweft/./app"));
        assert!(!safe_entry("Kitweft//app"));
        assert!(safe_entry("Kitweft/README.txt"));
        let wrong = if expected_name().ok() == Some("Kitweft-linux-aarch64-preview.tar.gz") {
            "Kitweft-linux-x86_64-preview.tar.gz"
        } else {
            "Kitweft-linux-aarch64-preview.tar.gz"
        };
        assert!(inspect(&std::env::temp_dir().join(wrong), Channel::Stable).is_err());
    }
    #[cfg(not(windows))]
    #[test]
    fn matching_local_archive_requires_its_checksum() {
        let Ok(name) = expected_name() else {
            return;
        };
        let folder =
            std::env::temp_dir().join(format!("kitweft-update-{}-a\\b", std::process::id()));
        fs::create_dir_all(folder.join("Kitweft")).unwrap();
        fs::write(folder.join("Kitweft/README.txt"), "preview").unwrap();
        let base = if cfg!(target_os = "macos") {
            "Kitweft.app"
        } else {
            "Kitweft"
        };
        let payload = if cfg!(target_os = "macos") {
            folder.join("Kitweft.app/Contents/MacOS/Kitweft")
        } else {
            folder.join("Kitweft/kitweft-desktop")
        };
        fs::create_dir_all(payload.parent().unwrap()).unwrap();
        fs::write(&payload, b"fixture").unwrap();
        let archive = folder.join(name);
        let pack = || {
            let status = if name.ends_with(".zip") {
                Command::new("zip")
                    .args(["-q", "-r", name, base])
                    .current_dir(&folder)
                    .status()
            } else {
                Command::new("tar")
                    .args(["-czf", name, base])
                    .current_dir(&folder)
                    .status()
            };
            assert!(
                status.is_ok_and(|status| status.success()),
                "archive test fixture tool unavailable"
            );
            fs::write(
                folder.join(format!("{name}.sha256")),
                format!("{}  {name}\n", digest(&archive).unwrap()),
            )
            .unwrap();
        };
        pack();
        assert!(inspect(&archive, Channel::Stable).is_err());
        fs::write(payload.with_file_name("kitweft-supervise"), b"fixture").unwrap();
        pack();
        assert!(inspect(&archive, Channel::Stable).unwrap().entries > 0);
        fs::write(
            folder.join(format!("{name}.sha256")),
            format!("{} *{name}\n", digest(&archive).unwrap()),
        )
        .unwrap();
        assert!(inspect(&archive, Channel::Beta).is_ok());
        fs::write(
            folder.join(format!("{name}.sha256")),
            format!("{}  {name}\n", "0".repeat(64)),
        )
        .unwrap();
        assert!(inspect(&archive, Channel::Stable).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}

/// Read-only data-format check before a local safety snapshot. No migration is performed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Eligibility {
    pub included: Vec<&'static str>,
    pub excluded: Vec<&'static str>,
    stamps: Vec<(&'static str, u64)>,
}
pub struct Checkpoint {
    pub id: String,
    pub reused: bool,
    pub files: usize,
    pub excluded: Vec<&'static str>,
}
const DATA_FILES: [(&str, u64); 4] = [
    ("groups.json", 1024 * 1024),
    ("last-workspace.json", 1024 * 1024),
    ("projects.json", 4 * 1024 * 1024),
    ("extensions.json", 128 * 1024),
];
fn small_json(
    settings: &Path,
    name: &str,
    limit: u64,
) -> io::Result<Option<(serde_json::Value, u64)>> {
    let path = settings.join(name);
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(io::Error::other(format!(
            "Unsupported {name} format or size"
        )));
    }
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(format!("{name} changed while checking")));
    }
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other(format!("Malformed {name}")))?;
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    Ok(Some((value, hash)))
}
pub fn eligibility(settings: &Path) -> io::Result<Eligibility> {
    let review = inspect_settings(settings)?;
    if review.included.is_empty() {
        return Err(io::Error::other("No supported local settings to back up"));
    }
    Ok(review)
}

/// A fresh installation has no checkpoint candidates but must still validate existing formats.
pub fn inspect_settings(settings: &Path) -> io::Result<Eligibility> {
    if settings.is_symlink() {
        return Err(io::Error::other("Settings directory cannot be a link"));
    }
    let mut included = Vec::new();
    let mut stamps = Vec::new();
    for (name, limit) in DATA_FILES {
        let Some((value, hash)) = small_json(settings, name, limit)? else {
            continue;
        };
        let valid = match name {
            "groups.json" => value.as_object().is_some_and(|map| {
                map.len() <= 10_000
                    && map.iter().all(|(path, label)| {
                        path.len() <= 4096
                            && label.as_str().is_some_and(|label| {
                                label.len() <= 256 && !label.chars().any(char::is_control)
                            })
                    })
            }),
            "last-workspace.json" => value.as_object().is_some_and(|map| {
                map.keys().all(|key| key == "root" || key == "file")
                    && map
                        .get("root")
                        .and_then(|v| v.as_str())
                        .is_some_and(|root| root.len() <= 4096 && Path::new(root).is_absolute())
                    && map.get("file").is_some_and(|v| {
                        v.is_null()
                            || v.as_str().is_some_and(|file| {
                                file.len() <= 4096
                                    && !Path::new(file).is_absolute()
                                    && Path::new(file)
                                        .components()
                                        .all(|part| matches!(part, Component::Normal(_)))
                            })
                    })
            }),
            "projects.json" => value.as_object().is_some_and(|map| {
                map.len() <= 10_000
                    && map.iter().all(|(path, entry)| {
                        path.len() <= 4096 && Path::new(path).is_absolute() && entry.is_object()
                    })
            }),
            "extensions.json" => value["version"] == 1 && value["tools"].is_array(),
            _ => false,
        };
        if !valid {
            return Err(io::Error::other(format!(
                "Unsupported or newer {name} format"
            )));
        }
        stamps.push((name, hash));
        if name != "extensions.json" {
            included.push(name);
        }
    }
    Ok(Eligibility {
        included,
        stamps,
        excluded: vec![
            "extensions.json",
            "usage.sqlite",
            "search indexes",
            "transcripts",
            "OS secrets",
        ],
    })
}
pub fn checkpoint(settings: &Path, reviewed: &Eligibility) -> io::Result<Checkpoint> {
    if &eligibility(settings)? != reviewed {
        return Err(io::Error::other(
            "Settings changed. Review the checkpoint again",
        ));
    }
    let (snapshot, reused) = crate::backups::create_selected(settings, &reviewed.included)?;
    if &eligibility(settings)? != reviewed {
        return Err(io::Error::other(format!(
            "Settings changed during checkpoint. Snapshot {} retained; review again",
            snapshot.id
        )));
    }
    Ok(Checkpoint {
        id: snapshot.id,
        reused,
        files: snapshot.files,
        excluded: reviewed.excluded.clone(),
    })
}
#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    #[test]
    fn installation_allows_empty_settings_but_rejects_newer_or_changed_data() {
        let dir = std::env::temp_dir().join(format!("kw-empty-review-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let empty = inspect_settings(&dir).unwrap();
        assert!(empty.included.is_empty());
        assert!(eligibility(&dir).is_err());
        fs::write(dir.join("extensions.json"), r#"{"version":1,"tools":[]}"#).unwrap();
        let tools = inspect_settings(&dir).unwrap();
        assert_ne!(empty, tools);
        assert!(tools.included.is_empty());
        fs::write(dir.join("extensions.json"), r#"{"version":2,"tools":[]}"#).unwrap();
        assert!(inspect_settings(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn supports_older_settings_and_preserves_previous_on_failure() {
        let root = std::env::temp_dir().join(format!("kw-update-data-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("groups.json"), "{}").unwrap();
        let ready = eligibility(&root).unwrap();
        assert_eq!(ready.included, ["groups.json"]);
        let first = checkpoint(&root, &ready).unwrap();
        assert!(
            root.join("backups")
                .join(format!("{}.json", first.id))
                .exists()
        );
        fs::write(root.join("extensions.json"), r#"{"version":2,"tools":[]}"#).unwrap();
        assert!(eligibility(&root).is_err());
        assert!(checkpoint(&root, &ready).is_err());
        assert!(
            root.join("backups")
                .join(format!("{}.json", first.id))
                .exists()
        );
        fs::remove_file(root.join("extensions.json")).unwrap();
        fs::write(root.join("groups.json"), "{").unwrap();
        assert!(eligibility(&root).is_err());
        assert!(
            root.join("backups")
                .join(format!("{}.json", first.id))
                .exists()
        );
        fs::remove_dir_all(root).unwrap();
    }
}

/// One-file rollback keeps the other app settings untouched.
#[derive(Clone, Debug)]
pub struct RecoveryPlan {
    pub id: String,
    pub preview: crate::backups::Preview,
}
pub struct RecoveryResult {
    pub file: String,
    pub previous: Option<PathBuf>,
}
pub fn preview_recovery(settings: &Path, id: &str, file: &str) -> io::Result<RecoveryPlan> {
    let preview = crate::backups::preview(settings, id, file)?;
    Ok(RecoveryPlan {
        id: id.to_owned(),
        preview,
    })
}
pub fn restore_recovery(settings: &Path, plan: &RecoveryPlan) -> io::Result<RecoveryResult> {
    let previous = crate::backups::restore(settings, &plan.id, &plan.preview)?;
    Ok(RecoveryResult {
        file: plan.preview.file.clone(),
        previous,
    })
}
#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn rollback_refuses_stale_preview_and_preserves_current_bytes() {
        let root = std::env::temp_dir().join(format!("kw-update-rollback-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("groups.json");
        fs::write(&file, r#"{"/project":"before"}"#).unwrap();
        let saved = crate::backups::create_selected(&root, &["groups.json"])
            .unwrap()
            .0;
        fs::write(&file, r#"{"/project":"current"}"#).unwrap();
        let stale = preview_recovery(&root, &saved.id, "groups.json").unwrap();
        fs::write(&file, r#"{"/project":"newer"}"#).unwrap();
        assert!(restore_recovery(&root, &stale).is_err());
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"/project":"newer"}"#
        );
        let fresh = preview_recovery(&root, &saved.id, "groups.json").unwrap();
        let result = restore_recovery(&root, &fresh).unwrap();
        assert_eq!(result.file, "groups.json");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            r#"{"/project":"before"}"#
        );
        assert_eq!(
            fs::read_to_string(result.previous.unwrap()).unwrap(),
            r#"{"/project":"newer"}"#
        );
        assert!(preview_recovery(&root, &saved.id, "secret.env").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
