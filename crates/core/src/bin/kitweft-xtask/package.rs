//! Stage both binaries privately and inspect the archive before publishing it locally.
use super::*;
use kitweft_core::updates::{
    digest,
    installer::{elf, pe},
};
use std::{
    ffi::OsString,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Stage(pub(super) PathBuf);
impl Stage {
    pub(super) fn new(parent: &Path) -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = parent.join(format!(".kw-pack-{}-{stamp}", std::process::id()));
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn verify(archive: &Path) -> io::Result<()> {
    use kitweft_core::updates::{
        Channel,
        installer::{Action, LocalReview, apply},
    };
    let archive = std::path::absolute(archive)?;
    let stage = Stage::new(&env::temp_dir().canonicalize()?)?;
    let prefix = &stage.0;
    let first = LocalReview::install(prefix, &archive, Channel::Beta)?;
    let stale = LocalReview::install(prefix, &archive, Channel::Beta)?;
    let hash = first.sha256().to_owned();
    first.confirm()?;
    if stale.confirm().is_ok() {
        return Err(io::Error::other("Stale installation approval was accepted"));
    }
    apply(prefix, Action::Verify)?;
    if cfg!(target_os = "macos") {
        verify_mac(&prefix.join("current/Kitweft.app"))?;
    }
    let saved =
        apply(prefix, Action::Uninstall)?.ok_or_else(|| io::Error::other("No rollback copy"))?;
    if prefix.join("current").try_exists()? {
        return Err(io::Error::other("Uninstall left an active version"));
    }
    let copies = kitweft_core::updates::installer::saved_copies(prefix)?;
    let [copy] = copies.as_slice() else {
        return Err(io::Error::other("Expected exactly one saved copy"));
    };
    let restore = copy.review(prefix)?;
    let receipt = saved.join("receipt.json");
    let original = fs::read(&receipt)?;
    let mut changed = original.clone();
    changed.push(b' ');
    fs::write(&receipt, changed)?;
    if copy.review(prefix).is_ok()
        || restore.confirm().is_ok()
        || prefix.join("current").try_exists()?
    {
        return Err(io::Error::other("Changed rollback receipt was accepted"));
    }
    fs::write(&receipt, original)?;
    LocalReview::rollback(prefix, &saved)?.confirm()?;
    apply(prefix, Action::Verify)?;
    drop(stage);
    println!(
        "PASS temporary install, receipt verification, uninstall and rollback · SHA-256 {}",
        hash
    );
    Ok(())
}

fn tool(name: &str) -> io::Result<Command> {
    #[cfg(windows)]
    let dir = PathBuf::from(
        env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Missing SystemRoot"))?,
    )
    .join("System32");
    #[cfg(not(windows))]
    let dir = PathBuf::from("/usr/bin");
    if !dir.is_absolute() {
        return Err(io::Error::other("Expected absolute system directory"));
    }
    let mut cmd = Command::new(dir.join(name));
    cmd.env_remove("TAR_OPTIONS")
        .env_remove("ZIPOPT")
        .env_remove("UNZIP")
        .env_remove("UNZIPOPT");
    Ok(cmd)
}
fn checked(cmd: &mut Command) -> io::Result<()> {
    let status = cmd.stdin(Stdio::null()).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} exited {status}",
            cmd.get_program().to_string_lossy()
        )))
    }
}
fn mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

fn build(target: Option<&str>, dev: bool) -> io::Result<()> {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.args([
        "build",
        "--locked",
        "-p",
        "kitweft-desktop",
        "-p",
        "kitweft-core",
        "--bin",
        "kitweft-desktop",
        "--bin",
        "kitweft-supervise",
        "--bin",
        "kitweft-install",
    ]);
    if !dev {
        cmd.arg("--release");
    }
    if let Some(target) = target {
        cmd.args(["--target", target]);
    }
    checked(&mut cmd)
}

fn verify_mac(bundle: &Path) -> io::Result<()> {
    for file in [
        bundle.to_owned(),
        bundle.join("Contents/MacOS/kitweft-supervise"),
    ] {
        checked(
            tool("codesign")?
                .args(["--verify", "--strict", "--all-architectures"])
                .arg(file),
        )?;
    }
    Ok(())
}
fn bundle_mac(
    stage: &Path,
    native: &Path,
    other: Option<&Path>,
    preview: bool,
) -> io::Result<PathBuf> {
    let bundle = stage.join("Kitweft.app");
    let bin = bundle.join("Contents/MacOS");
    fs::create_dir_all(&bin)?;
    for (src, dest) in [
        ("kitweft-desktop", "Kitweft"),
        ("kitweft-supervise", "kitweft-supervise"),
    ] {
        let dst = bin.join(dest);
        let local = native.join(src);
        if let Some(other) = other {
            checked(
                tool("lipo")?
                    .arg("-create")
                    .arg(&local)
                    .arg(other.join(src))
                    .arg("-output")
                    .arg(&dst),
            )?;
            checked(
                tool("lipo")?
                    .arg(&dst)
                    .args(["-verify_arch", "arm64", "x86_64"]),
            )?;
        } else {
            fs::copy(local, &dst)?;
        }
        mode(&dst, 0o755)?;
    }
    let plist = bundle.join("Contents/Info.plist");
    let suffix = if preview { "preview" } else { "local" };
    fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Kitweft</string>
<key>CFBundleIdentifier</key><string>dev.kitweft.{suffix}</string>
<key>CFBundleName</key><string>Kitweft</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>7</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>"#
        ),
    )?;
    checked(tool("plutil")?.arg("-lint").arg(plist))?;
    for file in [bin.join("kitweft-supervise"), bundle.clone()] {
        checked(
            tool("codesign")?
                .args(["--force", "--sign", "-", "--timestamp=none"])
                .arg(file),
        )?;
    }
    verify_mac(&bundle)?;
    Ok(bundle)
}

fn finish(temp: &Path, output: &Path) -> io::Result<()> {
    let filename = temp.file_name().unwrap().to_string_lossy();
    let sidecar = format!("{filename}.sha256");
    let checksum = temp.with_file_name(&sidecar);
    fs::write(&checksum, format!("{}  {filename}\n", digest(temp)?))?;
    mode(
        temp,
        if filename.starts_with("kitweft-install") {
            0o755
        } else {
            0o644
        },
    )?;
    mode(&checksum, 0o644)?;
    let dest = output.join(filename.as_ref());
    let hash = output.join(sidecar);
    for file in [&dest, &hash] {
        if file.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(io::Error::other("Refusing non-file package target"));
        }
    }
    fs::rename(temp, &dest)?;
    fs::rename(checksum, hash)?;
    println!("Verified {}", dest.display());
    Ok(())
}
fn compare(a: &Path, b: &Path) -> io::Result<()> {
    if digest(a)? != digest(b)? {
        return Err(io::Error::other("Archive payload differs from input"));
    }
    Ok(())
}
fn mac(temp: &Path, output: &Path, local: &Path, other: Option<&Path>) -> io::Result<()> {
    let bundle = bundle_mac(temp, local, other, true)?;
    let archive = temp.join("Kitweft-macos-universal-preview.zip");
    checked(
        tool("ditto")?
            .args(["-c", "-k", "--keepParent"])
            .arg(&bundle)
            .arg(&archive),
    )?;
    checked(tool("unzip")?.arg("-tq").arg(&archive))?;
    let verify = temp.join("verify");
    checked(tool("ditto")?.args(["-x", "-k"]).arg(&archive).arg(&verify))?;
    let extracted = verify.join("Kitweft.app");
    verify_mac(&extracted)?;
    for file in ["Contents/MacOS/Kitweft", "Contents/MacOS/kitweft-supervise"] {
        compare(&bundle.join(file), &extracted.join(file))?;
    }
    finish(&archive, output)
}

fn portable(temp: &Path, output: &Path, bin: &Path, windows: bool, arm: bool) -> io::Result<()> {
    let (target, files) = if windows {
        (
            if arm { "windows-arm64" } else { "windows-x64" },
            ["Kitweft.exe", "kitweft-supervise.exe"],
        )
    } else {
        (
            if arm { "linux-aarch64" } else { "linux-x86_64" },
            ["Kitweft/kitweft-desktop", "Kitweft/kitweft-supervise"],
        )
    };
    let ext = if windows { "zip" } else { "tar.gz" };
    let archive = temp.join(format!("Kitweft-{target}-preview.{ext}"));
    let staging = temp.join("payload");
    let verify = temp.join("verify");
    fs::create_dir_all(staging.join(files[0]).parent().unwrap())?;
    fs::create_dir(&verify)?;
    for (src, dst) in ["kitweft-desktop", "kitweft-supervise"].iter().zip(files) {
        let src = bin.join(format!("{src}{}", if windows { ".exe" } else { "" }));
        let dest = staging.join(dst);
        fs::copy(&src, &dest)?;
        let mut file = fs::File::open(&dest)?;
        if windows {
            pe(&mut file, arm)?;
        } else {
            elf(&mut file, arm)?;
        }
        mode(&dest, 0o755)?;
    }
    let readme = if windows {
        "README.txt"
    } else {
        "Kitweft/README.txt"
    };
    fs::write(
        staging.join(readme),
        "Kitweft local preview. Start the desktop executable from this folder. Device acceptance is pending.\n",
    )?;
    if windows && !cfg!(windows) {
        checked(
            tool("zip")?
                .current_dir(&staging)
                .arg("-q")
                .arg(&archive)
                .args(files)
                .arg(readme),
        )?;
        checked(
            tool("unzip")?
                .arg("-q")
                .arg(&archive)
                .arg("-d")
                .arg(&verify),
        )?;
    } else {
        let tar = if cfg!(windows) { "tar.exe" } else { "tar" };
        let mut cmd = tool(tar)?;
        cmd.current_dir(&staging)
            .arg(if windows { "-acf" } else { "-czf" })
            .arg(&archive);
        if windows {
            cmd.args(files).arg(readme);
        } else {
            cmd.arg("Kitweft");
        }
        checked(&mut cmd)?;
        checked(tool(tar)?.arg("-tf").arg(&archive).stdout(Stdio::null()))?;
        checked(tool(tar)?.arg("-xf").arg(&archive).arg("-C").arg(&verify))?;
    }
    for file in files {
        compare(&staging.join(file), &verify.join(file))?;
    }
    finish(&archive, output)
}

fn installer(temp: &Path, output: &Path, native: &Path, other: Option<&Path>) -> io::Result<()> {
    let name = format!("kitweft-install{}", std::env::consts::EXE_SUFFIX);
    let file = temp.join(&name);
    if let Some(other) = other {
        checked(
            tool("lipo")?
                .arg("-create")
                .arg(native.join(&name))
                .arg(other.join(&name))
                .arg("-output")
                .arg(&file),
        )?;
        checked(
            tool("lipo")?
                .arg(&file)
                .args(["-verify_arch", "arm64", "x86_64"]),
        )?;
        checked(
            tool("codesign")?
                .args(["--force", "--sign", "-", "--timestamp=none"])
                .arg(&file),
        )?;
        checked(
            tool("codesign")?
                .args(["--verify", "--strict", "--all-architectures"])
                .arg(&file),
        )?;
    } else {
        fs::copy(native.join(&name), &file)?;
        let mut input = fs::File::open(&file)?;
        if cfg!(windows) {
            pe(&mut input, cfg!(target_arch = "aarch64"))?;
        } else {
            elf(&mut input, cfg!(target_arch = "aarch64"))?;
        }
    }
    finish(&file, output)
}

pub fn run(command: &str, args: Vec<OsString>) -> io::Result<()> {
    let dev = command == "macos-dev";
    if args.len() > 1
        || dev
            && (!cfg!(target_os = "macos") || args.first().is_some_and(|arg| arg != "--universal"))
    {
        return Err(io::Error::other(
            "Usage: cargo xtask package [OUTPUT] or macos-dev [--universal] on macOS",
        ));
    }
    let target = env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("No Cargo target directory"))?
        .to_owned();
    let profile = if dev { "debug" } else { "release" };
    let native = target.join(profile);
    let output = if dev {
        native.clone()
    } else {
        args.first()
            .map(PathBuf::from)
            .unwrap_or_else(|| target.join("packages"))
    };
    fs::create_dir_all(&output)?;
    let output = output.canonicalize()?;
    let temp = Stage::new(&output)?;
    build(None, dev)?;
    if cfg!(target_os = "macos") {
        let other = if !dev || !args.is_empty() {
            let triple = if cfg!(target_arch = "aarch64") {
                "x86_64-apple-darwin"
            } else {
                "aarch64-apple-darwin"
            };
            build(Some(triple), dev)?;
            Some(target.join(triple).join(profile))
        } else {
            None
        };
        if dev {
            let bundle = bundle_mac(&temp.0, &native, other.as_deref(), false)?;
            let current = output.join("Kitweft.app");
            if current.exists() {
                if !current.symlink_metadata()?.is_dir()
                    || !fs::read_to_string(current.join("Contents/Info.plist"))?
                        .contains("<string>dev.kitweft.local</string>")
                {
                    return Err(io::Error::other(
                        "Refusing to replace an unrelated app bundle",
                    ));
                }
                let saved = output.join(format!(".previous-{}.app", std::process::id()));
                if saved.try_exists()? {
                    return Err(io::Error::other("Previous bundle already exists"));
                }
                fs::rename(&current, &saved)?;
                if let Err(e) = fs::rename(&bundle, &current) {
                    fs::rename(saved, current)?;
                    return Err(e);
                }
                println!("Previous bundle retained at {}", saved.display());
            } else {
                fs::rename(bundle, &current)?;
            }
            println!("Built {}", current.display());
            Ok(())
        } else {
            mac(&temp.0, &output, &native, other.as_deref())?;
            installer(&temp.0, &output, &native, other.as_deref())
        }
    } else if cfg!(any(windows, target_os = "linux"))
        && cfg!(any(target_arch = "aarch64", target_arch = "x86_64"))
    {
        portable(
            &temp.0,
            &output,
            &native,
            cfg!(windows),
            cfg!(target_arch = "aarch64"),
        )?;
        installer(&temp.0, &output, &native, None)
    } else {
        Err(io::Error::other("Unsupported packaging target"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(windows: bool, arm: bool) -> Vec<u8> {
        let mut data = vec![0; 128];
        if windows {
            data[..2].copy_from_slice(b"MZ");
            data[60] = 64;
            data[64..68].copy_from_slice(b"PE\0\0");
            data[68..70].copy_from_slice(&(if arm { 0xaa64u16 } else { 0x8664 }).to_le_bytes());
        } else {
            data[..6].copy_from_slice(b"\x7fELF\x02\x01");
            data[18] = if arm { 183 } else { 62 };
        }
        data
    }
    #[test]
    fn package_both_architectures_and_refuse_mismatched_companions() {
        let base = Stage::new(&env::temp_dir().canonicalize().unwrap()).unwrap();
        let output = base.0.join("packages [1]");
        fs::create_dir(&output).unwrap();
        for windows in [false, true] {
            for arm in [false, true] {
                let bin = Stage::new(&base.0).unwrap();
                let ext = if windows { ".exe" } else { "" };
                let desktop = bin.0.join(format!("kitweft-desktop{ext}"));
                let supervisor = bin.0.join(format!("kitweft-supervise{ext}"));
                fs::write(&desktop, fixture(windows, arm)).unwrap();
                fs::write(&supervisor, fixture(windows, !arm)).unwrap();
                let package = |arch| {
                    portable(
                        &Stage::new(&base.0).unwrap().0,
                        &output,
                        &bin.0,
                        windows,
                        arch,
                    )
                };
                assert!(package(arm).is_err());
                assert!(package(!arm).is_err());
                let mut bytes = fixture(windows, arm);
                bytes.push(1);
                fs::write(&supervisor, bytes).unwrap();
                package(arm).unwrap();
            }
        }
        let entries = fs::read_dir(&output)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 8);
        for sidecar in entries
            .iter()
            .filter(|path| path.extension().unwrap() == "sha256")
        {
            let filename = sidecar.file_stem().unwrap();
            let archive = output.join(filename);
            assert_eq!(
                fs::read_to_string(sidecar).unwrap(),
                format!(
                    "{}  {}\n",
                    digest(&archive).unwrap(),
                    filename.to_string_lossy()
                )
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    archive.metadata().unwrap().permissions().mode() & 0o777,
                    0o644
                );
            }
        }
    }
}
