//! Explicit checks against a user-selected GitHub repository. No automatic installation.
use super::{
    Channel,
    catalog::{self, Release},
    expected_name, inspect_checked,
};
use crate::{
    policy::{self, Action},
    remote::{self, assets},
};
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub repository: String,
    pub account: String,
    pub size: u64,
    pub notes: String,
    pub release: Release,
    root: PathBuf,
    account_id: u64,
    release_id: u64,
    asset: assets::Asset,
}

fn invalid() -> io::Error {
    io::Error::other("Release identity, publication state or SHA-256 did not match the catalog")
}

fn read(
    root: &Path,
    repository: &str,
    channel: Channel,
    mut get: impl FnMut(&str, bool) -> io::Result<Vec<u8>>,
) -> io::Result<Option<Review>> {
    let slug = format!("github.com/{repository}");
    if repository.len() > 160
        || remote::github_slug(&format!("https://{slug}"))
            .ok()
            .as_ref()
            != Some(&slug)
        || repository.split('/').any(|s| s.starts_with(['-', '.']))
    {
        return Err(io::Error::other("Enter a trusted GitHub owner/repository"));
    }
    let user: Value = serde_json::from_slice(&get("user", false)?)?;
    let account = user["login"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control))
        .ok_or_else(invalid)?;
    let account_id = user["id"].as_u64().filter(|n| *n > 0).ok_or_else(invalid)?;
    let bytes = get(
        &format!("repos/{repository}/contents/docs/site/releases.json"),
        true,
    )?;
    let Some(release) = catalog::select(&bytes, repository, channel)? else {
        return Ok(None);
    };
    let metadata: Value = serde_json::from_slice(&get(
        &format!("repos/{repository}/releases/tags/{}", release.version),
        false,
    )?)?;
    let release_id = metadata["id"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(invalid)?;
    let notes = format!("https://{slug}/releases/tag/{}", release.version);
    if metadata["tag_name"] != release.version
        || !metadata["html_url"]
            .as_str()
            .and_then(|url| url.strip_prefix("https://github.com/"))
            .and_then(|s| s.strip_suffix(&format!("/releases/tag/{}", release.version)))
            .is_some_and(|s| s.eq_ignore_ascii_case(repository))
        || metadata["draft"] != false
        || metadata["prerelease"] != (channel != Channel::Stable)
    {
        return Err(invalid());
    }
    let mut matches = assets::parse(&slug, account, &Value::Array(vec![metadata]))
        .into_iter()
        .filter(|a| a.name == release.asset);
    let asset = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some()
        || asset.size == 0
        || asset.size > 2 * 1024 * 1024 * 1024
        || asset.sha256 != release.sha256
    {
        return Err(invalid());
    }
    let current: Value = serde_json::from_slice(&get("user", false)?)?;
    if current["id"] != account_id || current["login"] != account {
        return Err(io::Error::other(
            "GitHub account changed during update check",
        ));
    }
    Ok(Some(Review {
        repository: repository.into(),
        account: account.into(),
        size: asset.size,
        release,
        root: root.to_owned(),
        account_id,
        release_id,
        asset,
        notes,
    }))
}

pub fn check(root: &Path, repository: &str, channel: Channel) -> io::Result<Option<Review>> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::other("Workspace unavailable"));
    }
    policy::check(&root, Action::RemoteAccess)?;
    read(&root, repository, channel, |endpoint, raw| {
        remote::release_read(&root, endpoint, raw)
    })
}

pub fn fetch(root: &Path, review: &Review, folder: &Path) -> io::Result<PathBuf> {
    if root.canonicalize()? != review.root {
        return Err(io::Error::other("Workspace changed"));
    }
    if !folder.is_absolute() || !folder.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(
            "Choose an existing downloads folder without links",
        ));
    }
    if folder.canonicalize()? != folder {
        return Err(invalid());
    }
    let current = check(root, &review.repository, review.release.channel)?;
    if current.as_ref() != Some(review) {
        return Err(io::Error::other(
            "Release changed. Check updates and review again.",
        ));
    }
    policy::check(root, Action::RemoteAccess)?;
    stage(folder, review, |dir, name| {
        assets::fetch_verified(root, &review.asset, dir, name).map_err(io::Error::other)
    })
}

fn stage(
    folder: &Path,
    review: &Review,
    download: impl FnOnce(&Path, &str) -> io::Result<PathBuf>,
) -> io::Result<PathBuf> {
    let name = expected_name()?;
    let dir = folder.join(format!(
        "Kitweft-{}-{}-{}",
        review.release.channel.label(),
        review.release.version,
        review.asset.id
    ));
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if folder.canonicalize()? != folder {
        return Err(invalid());
    }
    builder.create(&dir)?;
    let mut owned = Vec::new();
    let result = (|| {
        if dir.canonicalize()? != dir {
            return Err(invalid());
        }
        let archive = download(&dir, name)?;
        if archive != dir.join(name) || archive.canonicalize()? != archive {
            return Err(invalid());
        }
        let file = fs::File::open(&archive)?;
        owned.push((archive.clone(), file));
        if archive.symlink_metadata()?.len() != review.size {
            return Err(invalid());
        }
        inspect_checked(&archive, review.release.channel, &review.release.sha256)?;
        let sidecar = dir.join(format!("{name}.sha256"));
        if dir.canonicalize()? != dir {
            return Err(invalid());
        }
        let mut checksum = fs::File::create_new(&sidecar)?;
        owned.push((sidecar, checksum.try_clone()?));
        writeln!(checksum, "{}  {name}", review.release.sha256)?;
        checksum.sync_all()?;
        Ok(archive)
    })();
    if result.is_err() && dir.canonicalize().as_deref().ok() == Some(dir.as_path()) {
        for (path, handle) in owned {
            if let (Ok(now), Ok(original)) = (path.symlink_metadata(), handle.metadata()) {
                #[cfg(unix)]
                let same = {
                    use std::os::unix::fs::MetadataExt;
                    now.dev() == original.dev() && now.ino() == original.ino()
                };
                #[cfg(not(unix))]
                let same = now.created().is_ok()
                    && now.created().ok() == original.created().ok()
                    && now.len() == original.len()
                    && now.modified().ok() == original.modified().ok();
                if now.is_file() && same {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let _ = fs::remove_dir(&dir);
    }
    result
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn reviewed_download_rechecks_release_and_keeps_prior_files() {
        use std::{os::unix::fs::PermissionsExt, process::Command};
        const CHILD: &str = "KITWEFT_TEST_DOWNLOAD_ROOT";
        if std::env::var_os(CHILD).is_none() {
            let base = std::env::temp_dir().join(format!("kw-release-{}", std::process::id()));
            fs::create_dir(&base).unwrap();
            let base = base.canonicalize().unwrap();
            let root = base.join("work");
            fs::create_dir(&root).unwrap();
            let gh = base.join("gh");
            fs::write(&gh,r#"#!/bin/sh
set -eu
case "$*" in
"api --method GET user") cat user.json ;;
"api --method GET repos/team/kitweft/contents/docs/site/releases.json -H Accept: application/vnd.github.raw+json") cat catalog.json ;;
"api --method GET repos/team/kitweft/releases/tags/v1.2.3") cat release.json ;;
"release download v1.2.3 --repo github.com/team/kitweft --pattern Kitweft-"*" --output "*) printf x >>calls; cp archive "$9" ;;
*) exit 1 ;;
esac
"#).unwrap();
            fs::set_permissions(gh, fs::Permissions::from_mode(0o700)).unwrap();
            let output=Command::new(std::env::current_exe().unwrap())
                .args(["--exact","updates::download::tests::reviewed_download_rechecks_release_and_keeps_prior_files"])
                .env("KITWEFT_GH_MOCK_BIN",&base).env(CHILD,&root).env("HOME",&base).current_dir(&root).output().unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{output:?}"
            );
            fs::remove_dir_all(base).unwrap();
            return;
        }
        let root = std::env::current_dir().unwrap();
        assert_eq!(root.file_name().unwrap(), "work");
        assert!(
            root.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("kw-release-")
        );
        assert_eq!(PathBuf::from(std::env::var_os(CHILD).unwrap()), root);
        let archive = root.join("archive");
        if let Some(real) = std::env::var_os("KITWEFT_TEST_LOCAL_PREVIEW") {
            fs::copy(real, &archive).unwrap();
        } else {
            let (base, program) = if cfg!(target_os = "macos") {
                ("Kitweft.app", "Kitweft.app/Contents/MacOS/Kitweft")
            } else {
                ("Kitweft", "Kitweft/kitweft-desktop")
            };
            let binary = root.join(program);
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            fs::write(&binary, "fixture").unwrap();
            fs::write(binary.with_file_name("kitweft-supervise"), "fixture").unwrap();
            let status = if cfg!(target_os = "macos") {
                Command::new("zip")
                    .args(["-q", "-r", "archive.zip", base])
                    .status()
                    .unwrap()
            } else {
                Command::new("tar")
                    .args(["-czf", "archive", base])
                    .status()
                    .unwrap()
            };
            assert!(status.success());
            if cfg!(target_os = "macos") {
                fs::rename("archive.zip", &archive).unwrap();
            }
        }
        let hash = super::super::digest(&archive).unwrap();
        let (catalog, metadata) = fixture(&hash, archive.metadata().unwrap().len());
        fs::write("user.json", r#"{"login":"reviewer","id":42}"#).unwrap();
        fs::write("catalog.json", catalog.to_string()).unwrap();
        fs::write("release.json", metadata.to_string()).unwrap();
        let review = check(&root, "team/kitweft", Channel::Stable)
            .unwrap()
            .unwrap();
        assert!(
            check(&root, "team/kitweft", Channel::Beta)
                .unwrap()
                .is_none()
        );
        let retry = root.join("retry");
        fs::create_dir(&retry).unwrap();
        let malformed = root.join("malformed");
        fs::write(&malformed, b"invalid archive").unwrap();
        let mut broken = review.clone();
        broken.size = malformed.metadata().unwrap().len();
        broken.release.sha256 = super::super::digest(&malformed).unwrap();
        assert!(
            stage(&retry, &broken, |dir, name| {
                let path = dir.join(name);
                fs::copy(&malformed, &path)?;
                Ok(path)
            })
            .is_err()
        );
        assert_eq!(fs::read_dir(&retry).unwrap().count(), 0);
        let mut changed = metadata.clone();
        changed["assets"][0]["id"] = json!(200);
        fs::write("release.json", changed.to_string()).unwrap();
        assert!(fetch(&root, &review, &root).is_err());
        assert!(!root.join("calls").exists());
        fs::write("release.json", metadata.to_string()).unwrap();
        let result = fetch(&root, &review, &root).unwrap();
        assert_eq!(
            super::super::inspect(&result, Channel::Stable)
                .unwrap()
                .sha256,
            hash
        );
        assert!(fetch(&root, &review, &root).is_err());
        assert_eq!(fs::read_to_string("calls").unwrap(), "x");
        fs::write(&archive, "corrupt").unwrap();
        let alternate = root.join("other");
        fs::create_dir(&alternate).unwrap();
        assert!(fetch(&root, &review, &alternate).is_err());
        assert_eq!(fs::read_dir(alternate).unwrap().count(), 0);
        assert_eq!(super::super::digest(&result).unwrap(), hash);
    }
    use super::*;
    use serde_json::json;

    fn fixture(hash: &str, size: u64) -> (Value, Value) {
        let asset = expected_name().unwrap().replace("-preview", "-v1.2.3");
        let arch = if cfg!(target_os = "macos") {
            "universal"
        } else if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let catalog = json!({"schema":1,"releases":[{"channel":"stable","platform":std::env::consts::OS,"architecture":arch,
            "version":"v1.2.3","status":"published","installed":true,"launched":true,"verified":true,"sha256":hash,
            "url":format!("https://github.com/team/kitweft/releases/download/v1.2.3/{asset}")}]});
        let info = json!({"id":33,"tag_name":"v1.2.3","html_url":"https://github.com/team/kitweft/releases/tag/v1.2.3","draft":false,"prerelease":false,
            "assets":[{"name":asset,"size":size,"id":44,"state":"uploaded","digest":format!("sha256:{hash}")}]});
        (catalog, info)
    }

    #[test]
    fn channel_and_github_identity_must_agree() {
        let (catalog, metadata) = fixture(&"a".repeat(64), 17);
        let read_with = |info: &Value, changed: bool| {
            let mut calls = 0;
            read(
                Path::new("."),
                "team/kitweft",
                Channel::Stable,
                |endpoint, raw| {
                    calls += 1;
                    let value = match endpoint {
                        "user" => json!({"login":"reviewer","id":if calls>1 && changed{8}else{7}}),
                        "repos/team/kitweft/contents/docs/site/releases.json" => {
                            assert!(raw);
                            catalog.clone()
                        }
                        "repos/team/kitweft/releases/tags/v1.2.3" => {
                            assert!(!raw);
                            info.clone()
                        }
                        _ => panic!("unexpected endpoint"),
                    };
                    Ok(serde_json::to_vec(&value).unwrap())
                },
            )
        };
        let review = read_with(&metadata, false).unwrap().unwrap();
        assert_eq!(review.size, 17);
        let mut mixed = metadata.clone();
        mixed["html_url"] = json!("https://github.com/Team/Kitweft/releases/tag/v1.2.3");
        assert!(read_with(&mixed, false).unwrap().is_some());
        assert!(read_with(&metadata, true).is_err());
        for key in ["prerelease", "draft"] {
            let mut bad = metadata.clone();
            bad[key] = json!(true);
            assert!(read_with(&bad, false).is_err());
        }
        let mut bad = metadata;
        bad["assets"][0]["digest"] = json!(format!("sha256:{}", "b".repeat(64)));
        assert!(read_with(&bad, false).is_err());
        for repo in [
            "-x/y",
            "user:secret@host/repo",
            "a/../b",
            "user/project?token=x",
            "a/b.git",
        ] {
            assert!(
                read(Path::new("."), repo, Channel::Stable, |_, _| panic!(
                    "invalid repository reached the network"
                ))
                .is_err()
            );
        }
    }
}
