//! Download a reviewed asset without overwriting a file or launching its contents.
use super::*;
use std::fs;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Asset {
    pub repository: String,
    pub login: String,
    pub tag: String,
    pub name: String,
    pub sha256: String,
    pub id: u64,
    pub size: u64,
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 240
        && !name.starts_with(['.', '-'])
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
        && !matches!(
            name.split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase()
                .as_str(),
            "CON"
                | "NUL"
                | "AUX"
                | "PRN"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

pub(crate) fn parse(repository: &str, login: &str, rows: &Value) -> Vec<Asset> {
    let mut items = Vec::new();
    for release in rows.as_array().into_iter().flatten().take(10) {
        let Some(tag) = release["tag_name"].as_str().filter(|s| safe_name(s)) else {
            continue;
        };
        if release["draft"] != false {
            continue;
        }
        for file in release["assets"].as_array().into_iter().flatten() {
            let (Some(name), Some(id), Some(size), Some(hash)) = (
                file["name"].as_str(),
                file["id"].as_u64(),
                file["size"].as_u64(),
                file["digest"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("sha256:")),
            ) else {
                continue;
            };
            if !safe_name(name)
                || id == 0
                || file["state"] != "uploaded"
                || hash.len() != 64
                || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            items.push(Asset {
                repository: repository.into(),
                login: login.into(),
                tag: tag.into(),
                name: name.into(),
                sha256: hash.to_ascii_lowercase(),
                id,
                size,
            });
        }
    }
    items
}

pub fn list(root: &Path) -> Result<Vec<Asset>, String> {
    let repo = selected_github_repo(root)?;
    let slug = repo
        .strip_prefix("github.com/")
        .ok_or("Unsupported repository")?;
    let user: Value = serde_json::from_slice(&run("gh", root, &["api".into(), "user".into()])?)
        .map_err(|_| "Invalid GitHub user")?;
    let login = user["login"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or("Missing GitHub user")?;
    let rows = gh_json(
        root,
        &[
            "api",
            "--method",
            "GET",
            &format!("repos/{slug}/releases?per_page=10"),
        ],
    )?;
    Ok(parse(&repo, login, &rows))
}

pub fn download(root: &Path, expected: &Asset, folder: &Path) -> Result<PathBuf, String> {
    if !folder.is_absolute()
        || !folder.is_dir()
        || folder.canonicalize().as_deref().ok() != Some(folder)
    {
        return Err("Use an existing absolute, canonical destination folder".into());
    }
    if !list(root)?.contains(expected) {
        return Err("Release, account or repository changed. Refresh and review again.".into());
    }
    fetch_verified(root, expected, folder, &expected.name)
}

pub(crate) fn fetch_verified(
    root: &Path,
    expected: &Asset,
    folder: &Path,
    filename: &str,
) -> Result<PathBuf, String> {
    if !safe_name(filename) || !safe_name(&expected.name) || !safe_name(&expected.tag) {
        return Err("Invalid asset name or tag".into());
    }
    let mut output = expected.clone();
    output.name = filename.to_owned();
    save(folder, &output, |temp| {
        run_with_timeout(
            "gh",
            root,
            &[
                "release".into(),
                "download".into(),
                expected.tag.clone().into(),
                "--repo".into(),
                expected.repository.clone().into(),
                "--pattern".into(),
                expected.name.clone().into(),
                "--output".into(),
                temp.as_os_str().to_owned(),
            ],
            Duration::from_secs(1800),
        )?;
        Ok(())
    })
}

fn save(
    folder: &Path,
    asset: &Asset,
    fetch: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let target = folder.join(&asset.name);
    if target.symlink_metadata().is_ok() {
        return Err("Destination already exists".into());
    }
    let dir = folder.join(format!(
        ".kitweft-download-{}-{}",
        std::process::id(),
        asset.id
    ));
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).map_err(|e| e.to_string())?;
    let temp = dir.join("asset.part");
    let result = (|| {
        fetch(&temp)?;
        let meta = temp.symlink_metadata().map_err(|e| e.to_string())?;
        if !meta.is_file()
            || meta.len() != asset.size
            || crate::updates::digest(&temp).map_err(|e| e.to_string())? != asset.sha256
        {
            return Err("Downloaded asset failed size or SHA-256 verification".into());
        }
        match fs::hard_link(&temp, &target) {
            Ok(()) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
                ) =>
            {
                copy_new(&temp, &target).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(format!("Cannot save without overwriting: {e}")),
        }
        Ok(target)
    })();
    let _ = fs::remove_file(temp);
    let _ = fs::remove_dir(dir);
    result
}

// Some removable volumes cannot hard-link the verified file. Never remove a
// destination by name on failure: a concurrent writer may have replaced it.
fn copy_new(source: &Path, target: &Path) -> io::Result<()> {
    let mut input = fs::File::open(source)?;
    let mut output = fs::File::create_new(target)?;
    io::copy(&mut input, &mut output)
        .and_then(|_| output.sync_all())
        .map_err(|e| {
            io::Error::other(format!(
                "Copy failed. Inspect the incomplete file at {}: {e}",
                target.display()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("kw-gh-{}-{now}", std::process::id()))
    }

    #[test]
    fn copy_fallback_keeps_a_concurrent_destination() {
        let dir = fixture();
        fs::create_dir(&dir).unwrap();
        let from = dir.join("verified");
        let to = dir.join("out");
        fs::write(&from, b"abc").unwrap();
        copy_new(&from, &to).unwrap();
        fs::write(&from, b"def").unwrap();
        assert_eq!(
            copy_new(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(to).unwrap(), b"abc");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn download_revalidates_identity_and_uses_only_the_mock() {
        use std::os::unix::fs::PermissionsExt;
        const FLAG: &str = "KITWEFT_ASSET_MOCK";
        if std::env::var_os(FLAG).is_some() {
            let work = std::env::current_dir().unwrap();
            let folder = work.parent().unwrap().join("out");
            let asset = list(&work).unwrap().pop().unwrap();
            let mut stale = asset.clone();
            stale.login = "old".into();
            assert!(download(&work, &stale, &folder).is_err());
            assert!(!work.join("called").exists());
            stale = asset.clone();
            stale.id += 1;
            assert!(download(&work, &stale, &folder).is_err());
            assert!(!work.join("called").exists());
            let path = download(&work, &asset, &folder).unwrap();
            assert_eq!(fs::read(path).unwrap(), b"abc");
            assert_eq!(fs::read(work.join("called")).unwrap(), b"x");
            return;
        }
        let base = fixture();
        fs::create_dir(&base).unwrap();
        let work = base.join("repo");
        fs::create_dir(&work).unwrap();
        fs::create_dir(base.join("out")).unwrap();
        let mock = base.join("gh");
        fs::write(&mock,r#"#!/bin/sh
set -eu
case "$*" in
'api user') echo '{"login":"alice"}' ;;
'api --method GET repos/club/code/releases?per_page=10') echo '[{"tag_name":"v1","draft":false,"assets":[{"id":17,"state":"uploaded","size":3,"name":"test.zip","digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]' ;;
'release download v1 --repo github.com/club/code --pattern test.zip --output '*) printf x >>called; printf abc >"$9" ;;
*) exit 1 ;;
esac
"#).unwrap();
        fs::set_permissions(mock, fs::Permissions::from_mode(0o700)).unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "remote",
                "add",
                "origin",
                "https://github.com/club/code.git",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&work)
                    .env("HOME", &base)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .current_dir(&work)
            .env("HOME", &base)
            .env(FLAG, "1")
            .env("KITWEFT_GH_MOCK_BIN", &base)
            .args([
                "--exact",
                "remote::assets::tests::download_revalidates_identity_and_uses_only_the_mock",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(base).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn asset_names_and_checksums_are_verified_before_publication() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut row = json!([{"tag_name":"v1","draft":false,"assets":[{"name":"app.zip","state":"uploaded","digest":format!("sha256:{hash}"),"size":3,"id":1}]}]);
        let asset = parse("github.com/test/demo", "alice", &row).pop().unwrap();
        for name in [
            "../app", "*.zip", "-a", "CON.zip", "x:y", "a?", "a\\b", "NUL", "",
        ] {
            row[0]["assets"][0]["name"] = json!(name);
            assert!(parse("github.com/test/demo", "alice", &row).is_empty());
        }
        let dir = fixture();
        fs::create_dir(&dir).unwrap();
        let target = dir.join("app.zip");
        for bytes in ["ab", "abd"] {
            assert!(
                save(&dir, &asset, |temp| fs::write(temp, bytes)
                    .map_err(|e| e.to_string()))
                .is_err()
            );
            assert!(!target.exists());
        }
        assert!(
            save(&dir, &asset, |temp| {
                fs::write(&target, b"mine").unwrap();
                fs::write(temp, b"abc").map_err(|e| e.to_string())
            })
            .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"mine");
        fs::remove_file(&target).unwrap();
        assert_eq!(
            save(&dir, &asset, |temp| fs::write(temp, b"abc")
                .map_err(|e| e.to_string()))
            .unwrap(),
            target
        );
        assert_eq!(fs::read(&target).unwrap(), b"abc");
        assert!(save(&dir, &asset, |_| panic!("must not fetch")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
