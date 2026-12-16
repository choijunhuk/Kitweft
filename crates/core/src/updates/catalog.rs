//! Select a published package for this host from the same release index as the download page.
use super::Channel;
use serde_json::Value;
use std::{cmp::Ordering, io};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub sha256: String,
    pub asset: String,
    pub url: String,
    pub channel: Channel,
}

fn version(value: &str, channel: Channel) -> Option<(Vec<u64>, Option<Vec<String>>)> {
    let value = value.strip_prefix('v').unwrap_or(value);
    let (core, suffix) = value
        .split_once('-')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    let numbers = core
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<u64>, _>>()
        .ok()?;
    if numbers.len() != 3 || (channel == Channel::Stable && suffix.is_some()) {
        return None;
    }
    if suffix.is_some_and(|part| part.split('.').any(str::is_empty)) {
        return None;
    }
    let suffix = suffix.map(|part| part.split('.').map(str::to_owned).collect::<Vec<_>>());
    if suffix.as_ref().is_some_and(|parts| {
        parts.is_empty()
            || parts
                .iter()
                .any(|s| !s.bytes().all(|b| b.is_ascii_alphanumeric()))
    }) {
        return None;
    }
    Some((numbers, suffix))
}

fn order(left: &str, right: &str, channel: Channel) -> Ordering {
    let (left, ls) = version(left, channel).expect("validated");
    let (right, rs) = version(right, channel).expect("validated");
    left.cmp(&right).then_with(|| match (ls, rs) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a
            .iter()
            .zip(&b)
            .find_map(|(a, b)| {
                let cmp = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    _ => a.cmp(b),
                };
                (cmp != Ordering::Equal).then_some(cmp)
            })
            .unwrap_or_else(|| a.len().cmp(&b.len())),
    })
}

fn token(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('.')
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn url(value: &str, repository: &str, tag: &str, asset: &str) -> bool {
    let Some(path) = value.strip_prefix("https://github.com/") else {
        return false;
    };
    let mut parts = path.split('/');
    let (
        Some(owner),
        Some(repo),
        Some("releases"),
        Some("download"),
        Some(found_tag),
        Some(found_asset),
        None,
    ) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    )
    else {
        return false;
    };
    let Some((expected_owner, expected_repo)) = repository.split_once('/') else {
        return false;
    };
    token(owner)
        && token(repo)
        && token(found_tag)
        && token(found_asset)
        && owner.eq_ignore_ascii_case(expected_owner)
        && repo.eq_ignore_ascii_case(expected_repo)
        && found_tag == tag
        && found_asset == asset
}

fn asset_name(expected: &str, tag: &str, actual: &str) -> bool {
    let Some((stem, extension)) = expected.rsplit_once("-preview") else {
        return false;
    };
    actual == expected
        || actual == format!("{stem}{extension}")
        || actual == format!("{stem}-{tag}{extension}")
}

pub fn select(bytes: &[u8], repository: &str, channel: Channel) -> io::Result<Option<Release>> {
    select_for(
        bytes,
        repository,
        channel,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Select and inspect a stable archive for a package-manager manifest on any build host.
pub fn stable_archive(
    bytes: &[u8],
    repository: &str,
    dir: &std::path::Path,
    platform: &str,
    arch: &str,
) -> io::Result<Option<Release>> {
    let Some(release) = select_for(bytes, repository, Channel::Stable, platform, arch)? else {
        return Ok(None);
    };
    if release.asset.contains("-preview.") {
        return Err(io::Error::other(
            "Preview assets cannot be published as stable packages",
        ));
    }
    let file = dir.canonicalize()?.join(&release.asset);
    super::inspect_package(
        &file,
        Channel::Stable,
        &release.sha256,
        &release.asset,
        platform,
    )?;
    Ok(Some(release))
}

fn select_for(
    bytes: &[u8],
    repository: &str,
    channel: Channel,
    platform: &str,
    arch: &str,
) -> io::Result<Option<Release>> {
    if bytes.len() > 1024 * 1024
        || !repository
            .split_once('/')
            .is_some_and(|(a, b)| token(a) && token(b))
    {
        return Err(io::Error::other("Invalid release index or repository"));
    }
    let data: Value = serde_json::from_slice(bytes)?;
    let rows = data["releases"]
        .as_array()
        .filter(|_| data["schema"] == 1)
        .ok_or_else(|| io::Error::other("Invalid release index"))?;
    if rows.len() > 1000 {
        return Err(io::Error::other("Release index too large"));
    }
    let expected = super::package_name(platform, arch)?;
    let architecture = if platform == "macos" {
        "universal"
    } else if arch == "aarch64" {
        "arm64"
    } else {
        "x64"
    };
    let mut best: Option<Release> = None;
    let mut seen = std::collections::HashMap::<String, (String, String)>::new();
    for row in rows {
        if row["status"] != "published"
            || row["verified"] != true
            || row["installed"] != true
            || row["launched"] != true
            || row["channel"].as_str() != Some(channel.label())
            || row["platform"] != platform
            || row["architecture"] != architecture
        {
            continue;
        }
        let (Some(tag), Some(hash), Some(link)) = (
            row["version"].as_str(),
            row["sha256"].as_str(),
            row["url"].as_str(),
        ) else {
            continue;
        };
        let asset = link.rsplit('/').next().unwrap_or_default();
        if version(tag, channel).is_none()
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !asset_name(expected, tag, asset)
            || !url(link, repository, tag, asset)
        {
            continue;
        }
        let release = Release {
            version: tag.into(),
            sha256: hash.to_ascii_lowercase(),
            asset: asset.into(),
            url: link.into(),
            channel,
        };
        if let Some((digest, prior_url)) = seen.insert(
            release.version.clone(),
            (release.sha256.clone(), release.url.clone()),
        ) && (digest != release.sha256 || prior_url != release.url)
        {
            return Err(io::Error::other("Conflicting release entries"));
        }
        match &best {
            Some(current)
                if order(&release.version, &current.version, channel) == Ordering::Less => {}
            _ => best = Some(release),
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row(version: &str, hash: &str) -> Value {
        json!({"status":"published","verified":true,"installed":true,"launched":true,
            "channel":"beta","platform":std::env::consts::OS,
            "architecture":if cfg!(target_os="macos"){"universal"}else if cfg!(target_arch="aarch64"){"arm64"}else{"x64"},
            "version":version,"sha256":hash,
            "url":format!("https://github.com/team/kitweft/releases/download/{version}/{}",super::super::expected_name().unwrap())})
    }
    #[test]
    fn empty_and_unverified_indices_never_offer_an_asset() {
        assert_eq!(
            select(
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../docs/site/releases.json"
                )),
                "team/kitweft",
                Channel::Beta
            )
            .unwrap(),
            None
        );
        let mut item = row("1.2.0-rc.1", &"a".repeat(64));
        item["installed"] = json!(false);
        assert_eq!(
            select(
                json!({"schema":1,"releases":[item]}).to_string().as_bytes(),
                "team/kitweft",
                Channel::Beta
            )
            .unwrap(),
            None
        );
    }
    #[test]
    fn selects_numeric_prerelease_and_rejects_conflicts_and_wrong_targets() {
        let a = row("1.2.0-rc.9", &"a".repeat(64));
        let b = row("1.2.0-rc.10", &"b".repeat(64));
        let rows = json!({"schema":1,"releases":[a,b]});
        assert_eq!(
            select(rows.to_string().as_bytes(), "team/kitweft", Channel::Beta)
                .unwrap()
                .unwrap()
                .version,
            "1.2.0-rc.10"
        );
        assert_eq!(
            select(rows.to_string().as_bytes(), "other/kitweft", Channel::Beta).unwrap(),
            None
        );
        assert_eq!(
            select(rows.to_string().as_bytes(), "team/kitweft", Channel::Stable).unwrap(),
            None
        );
        let mut bad = row("1.2.0-rc.10", &"c".repeat(64));
        bad["url"] = json!(format!(
            "https://github.com/team/kitweft/releases/download/1.2.0-rc.10/{}",
            super::super::expected_name().unwrap()
        ));
        assert!(
            select(
                json!({"schema":1,"releases":[row("1.2.0-rc.10",&"b".repeat(64)),bad]})
                    .to_string()
                    .as_bytes(),
                "team/kitweft",
                Channel::Beta
            )
            .is_err()
        );
        for link in [
            "https://evil.com/team/kitweft/releases/download/1.2.0-rc.10/app.zip",
            "https://github.com/team/kitweft/releases/download/1.2.0-rc.10/../app.zip",
            "https://github.com/team/kitweft/releases/download/1.2.0-rc.10/app.zip?token=x",
        ] {
            let mut item = row("1.2.0-rc.10", &"b".repeat(64));
            item["url"] = json!(link);
            assert_eq!(
                select(
                    json!({"schema":1,"releases":[item]}).to_string().as_bytes(),
                    "team/kitweft",
                    Channel::Beta
                )
                .unwrap(),
                None
            );
        }
    }
    #[test]
    fn canonical_names_and_malformed_versions_follow_the_installer_target() {
        let tag = "v2.3.4";
        let expected = super::super::expected_name().unwrap();
        let (stem, ext) = expected.rsplit_once("-preview").unwrap();
        for asset in [format!("{stem}{ext}"), format!("{stem}-{tag}{ext}")] {
            let mut item = row(tag, &"d".repeat(64));
            item["channel"] = json!("stable");
            item["url"] = json!(format!(
                "https://github.com/team/kitweft/releases/download/{tag}/{asset}"
            ));
            assert_eq!(
                select(
                    json!({"schema":1,"releases":[item]}).to_string().as_bytes(),
                    "team/kitweft",
                    Channel::Stable
                )
                .unwrap()
                .unwrap()
                .asset,
                asset
            );
            item.as_object_mut().unwrap().remove("channel");
            assert!(
                select(
                    json!({"schema":1,"releases":[item]}).to_string().as_bytes(),
                    "team/kitweft",
                    Channel::Stable
                )
                .unwrap()
                .is_none()
            );
        }
        for bad_tag in [
            "",
            "v1.2.3+build",
            "1.2",
            "1.2.3-rc..2",
            "1.2.3-rc.10/extra",
            "1.2.3-",
        ] {
            assert!(version(bad_tag, Channel::Beta).is_none(), "{bad_tag}");
        }
        for asset in [
            "other.zip",
            "../app.zip",
            "Kitweft-macos-universal-v2.3.4.exe",
        ] {
            assert!(!asset_name(expected, tag, asset));
        }
    }
}
