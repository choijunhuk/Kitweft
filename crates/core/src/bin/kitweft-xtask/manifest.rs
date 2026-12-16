//! Generate a local draft from published catalog entries and independently checked archives.
use super::package::Stage;
use kitweft_core::updates::catalog::stable_archive;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    path::Path,
};

fn version(tag: &str) -> io::Result<&str> {
    let v = tag.strip_prefix('v').unwrap_or(tag);
    if v.split('.').count() != 3
        || !v.split('.').all(|n| {
            !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit())
                && (n.len() == 1 || !n.starts_with('0'))
        })
    {
        return Err(io::Error::other("Noncanonical stable version"));
    }
    Ok(v)
}

fn render(
    manager: &str,
    repo: &str,
    bytes: &[u8],
    dir: &Path,
) -> io::Result<Vec<(&'static str, String)>> {
    let missing = || io::Error::other("No verified stable release for this package manager");
    match manager {
        "homebrew" => {
            let release =
                stable_archive(bytes, repo, dir, "macos", "aarch64")?.ok_or_else(missing)?;
            let v = version(&release.version)?;
            let hash = &release.sha256;
            let url = &release.url;
            Ok(vec![(
                "kitweft.rb",
                format!(
                    r#"cask "kitweft" do
  version "{v}"
  sha256 "{hash}"

  url "{url}"
  name "Kitweft"
  desc "Local workspace for development projects, services and AI sessions"
  homepage "https://github.com/{repo}"

  app "Kitweft.app"
end
"#
                ),
            )])
        }
        "winget" => {
            let mut installers = String::new();
            let mut tag = None;
            for (arch, label) in [("x86_64", "x64"), ("aarch64", "arm64")] {
                let Some(release) = stable_archive(bytes, repo, dir, "windows", arch)? else {
                    continue;
                };
                if tag.as_ref().is_some_and(|v| v != &release.version) {
                    return Err(io::Error::other(
                        "Windows architectures have different stable tags",
                    ));
                }
                tag = Some(release.version);
                installers.push_str(&format!("  - Architecture: {label}\n    InstallerUrl: '{}'\n    InstallerSha256: '{}'\n",release.url,release.sha256.to_ascii_uppercase()));
            }
            let tag = tag.ok_or_else(missing)?;
            let v = version(&tag)?;
            let common = format!(
                "PackageIdentifier: Kitweft.Kitweft\nPackageVersion: '{v}'\nManifestVersion: 1.31.0\n"
            );
            Ok(vec![
                (
                    "Kitweft.Kitweft.yaml",
                    format!("{common}ManifestType: version\nDefaultLocale: en-US\n"),
                ),
                (
                    "Kitweft.Kitweft.locale.en-US.yaml",
                    format!(
                        r#"{common}ManifestType: defaultLocale
PackageLocale: en-US
Publisher: Kitweft
PackageName: Kitweft
PackageUrl: 'https://github.com/{repo}'
License: AGPL-3.0
ShortDescription: Local workspace for development projects, services and AI sessions
"#
                    ),
                ),
                (
                    "Kitweft.Kitweft.installer.yaml",
                    format!(
                        r#"{common}ManifestType: installer
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: Kitweft.exe
    PortableCommandAlias: kitweft
  - RelativeFilePath: kitweft-supervise.exe
    PortableCommandAlias: kitweft-supervise
Installers:
{installers}"#
                    ),
                ),
            ])
        }
        _ => Err(io::Error::other("Choose homebrew or winget")),
    }
}

pub(super) fn run(manager: &OsStr, args: Vec<OsString>) -> io::Result<()> {
    let [repo, index, dir, out] = args.as_slice() else {
        return Err(io::Error::other(
            "Expected OWNER/REPO INDEX ARCHIVES NEW_DIR",
        ));
    };
    let mut bytes = Vec::new();
    let source = Path::new(index);
    if !source.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Expected a catalog file"));
    }
    fs::File::open(source)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    let files = render(
        manager.to_str().unwrap_or_default(),
        repo.to_str().unwrap_or_default(),
        &bytes,
        Path::new(dir),
    )?;
    let out = std::path::absolute(out)?;
    let parent = out
        .parent()
        .ok_or_else(|| io::Error::other("Choose a new output directory"))?;
    let stage = Stage::new(parent)?;
    let draft = stage.0.join("draft");
    fs::create_dir(&draft)?;
    for (name, text) in files {
        let mut output = fs::File::create_new(draft.join(name))?;
        output.write_all(text.as_bytes())?;
        output.sync_all()?;
    }
    if out.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(draft, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_tags_have_three_numeric_components() {
        assert_eq!(version("v2.10.0").unwrap(), "2.10.0");
        for value in ["v1.0", "v01.0.1", "v1..2", "1.2.3-beta", "1.2.'", "1.2.+3"] {
            assert!(version(value).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn both_architectures_keep_the_companion_and_never_replace_output() {
        let temp = Stage::new(&std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = &temp.0;
        let mut rows = Vec::new();
        for arch in ["x64", "arm64"] {
            let name = format!("Kitweft-windows-{arch}-v1.2.3.zip");
            fs::write(dir.join("Kitweft.exe"), arch).unwrap();
            fs::write(dir.join("kitweft-supervise.exe"), "fixture").unwrap();
            assert!(
                std::process::Command::new("zip")
                    .current_dir(dir)
                    .args(["-q", &name, "Kitweft.exe", "kitweft-supervise.exe"])
                    .status()
                    .unwrap()
                    .success()
            );
            rows.push(serde_json::json!({"status":"published","verified":true,"installed":true,"launched":true,"channel":"stable","version":"v1.2.3","platform":"windows","architecture":arch,"url":format!("https://github.com/org/repo/releases/download/v1.2.3/{name}"),"sha256":kitweft_core::updates::digest(&dir.join(&name)).unwrap()}));
        }
        let catalog = serde_json::json!({"schema":1,"releases":rows}).to_string();
        let index = dir.join("index.json");
        fs::write(&index, &catalog).unwrap();
        let out = dir.join("out");
        let args = vec![
            OsString::from("org/repo"),
            index.into_os_string(),
            dir.clone().into_os_string(),
            out.clone().into_os_string(),
        ];
        run(OsStr::new("winget"), args.clone()).unwrap();
        let file = out.join("Kitweft.Kitweft.installer.yaml");
        let text = fs::read_to_string(&file).unwrap();
        for expected in [
            "Architecture: x64",
            "Architecture: arm64",
            "kitweft-supervise.exe",
            "ManifestType: installer",
        ] {
            assert!(text.contains(expected));
        }
        assert_eq!(fs::read_dir(&out).unwrap().count(), 3);
        assert!(run(OsStr::new("winget"), args).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), text);
        assert!(render("winget", "org/other", catalog.as_bytes(), dir).is_err());
        fs::write(dir.join("Kitweft-windows-x64-v1.2.3.zip"), "changed").unwrap();
        assert!(render("winget", "org/repo", catalog.as_bytes(), dir).is_err());
    }
    #[test]
    fn refuses_empty_unpublished_or_untrusted_catalogs() {
        for manager in ["homebrew", "winget"] {
            for bytes in [
                r#"{"schema":1,"releases":[]}"#,
                r#"{"schema":1,"releases":[{"channel":"stable","status":"preview"}]}"#,
            ] {
                assert!(render(manager, "org/repo", bytes.as_bytes(), Path::new(".")).is_err());
            }
            assert!(
                render(
                    manager,
                    "bad/repo'\n",
                    br#"{"schema":1,"releases":[]}"#,
                    Path::new(".")
                )
                .is_err()
            );
        }
    }
}
