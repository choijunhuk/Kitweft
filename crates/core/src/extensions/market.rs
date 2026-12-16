//! User-selected GitHub catalog. Only detached signatures from local signers are accepted.
use super::*;
use crate::{policy, remote};

pub struct Catalog {
    pub entries: Vec<CatalogEntry>,
    pub repository: String,
    directory: PathBuf,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        if self.directory.canonicalize().ok().as_ref() == Some(&self.directory) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

pub fn browse(
    repository: &str,
    query: &str,
    settings: &Path,
    workspace: &Path,
) -> io::Result<Catalog> {
    let slug = format!("github.com/{repository}");
    if repository.len() > 160
        || query.len() > 160
        || remote::github_slug(&format!("https://{slug}")).as_ref() != Ok(&slug)
        || repository.split('/').any(|s| s.starts_with(['-', '.']))
    {
        return Err(io::Error::other(
            "Enter a GitHub owner/repository and a search of up to 160 bytes",
        ));
    }
    let workspace = workspace.canonicalize()?;
    policy::check(&workspace, policy::Action::RemoteAccess)?;
    if !settings
        .with_file_name("extension-signers")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
    {
        return Err(io::Error::other(
            "Configure trusted publishers in extension-signers before browsing",
        ));
    }
    let bytes = remote::release_read(
        &workspace,
        &format!("repos/{repository}/contents/kitweft-catalog.json"),
        true,
    )?;
    policy::check(&workspace, policy::Action::RemoteAccess)?;
    unpack(&bytes, repository, query, settings, &workspace)
}

pub(super) fn unpack(
    bytes: &[u8],
    repository: &str,
    query: &str,
    settings: &Path,
    workspace: &Path,
) -> io::Result<Catalog> {
    let invalid = || io::Error::other("Invalid signed extension catalog");
    let data = unique_settings(bytes)?;
    let rows = data["entries"]
        .as_array()
        .filter(|v| v.len() <= 64 && data["schema"] == 1)
        .ok_or_else(invalid)?;
    let directory = std::env::temp_dir().canonicalize()?.join(format!(
        "kitweft-market-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ));
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory)?;
    let mut market = Catalog {
        directory,
        repository: repository.into(),
        entries: Vec::new(),
    };
    let query = query.to_lowercase();
    for (index, row) in rows.iter().enumerate() {
        let manifest = row["manifest"]
            .as_str()
            .filter(|s| s.len() <= MAX_CONFIG as usize)
            .ok_or_else(invalid)?;
        let sig = row["signature"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= MAX_CONFIG as usize)
            .ok_or_else(invalid)?;
        let fields = unique_settings(manifest.as_bytes())?;
        let publisher = fields["publisher"]
            .as_str()
            .filter(|s| valid_name(s) && fields["unsigned"] == false)
            .ok_or_else(invalid)?;
        if !["name", "publisher", "version"].iter().any(|k| {
            fields[*k]
                .as_str()
                .is_some_and(|s| s.to_lowercase().contains(&query))
        }) {
            continue;
        }
        let path = market.directory.join(format!("{index}.json"));
        fs::File::create_new(path.with_extension("json.sig"))?.write_all(sig.as_bytes())?;
        // Check publisher trust before resolving any executable path supplied by a repository.
        signature::verify(&path, settings, publisher, manifest.as_bytes(), false)?;
        fs::File::create_new(&path)?.write_all(manifest.as_bytes())?;
    }
    market.entries = catalog(&market.directory, "", settings, workspace)?;
    for entry in &mut market.entries {
        entry.verified_at_search = true;
    }
    Ok(market)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_sources_before_network_and_unsigned_manifests_before_resolution() {
        let root = Path::new(".");
        for repo in [
            "../x",
            "org/repo?ref=x",
            "org/a/b",
            "https://github.com/a/b",
            "org/a.git",
        ] {
            assert_eq!(
                browse(repo, "", root, root).err().unwrap().kind(),
                io::ErrorKind::Other
            );
        }
        let bytes=json!({"schema":1,"entries":[{"manifest":r#"{"unsigned":true,"publisher":"Example"}"#,"signature":"fake"}]}).to_string();
        assert!(unpack(bytes.as_bytes(), "org/repo", "", root, root).is_err());
        assert!(
            unpack(
                br#"{"schema":1,"schema":1,"entries":[]}"#,
                "org/repo",
                "",
                root,
                root
            )
            .is_err()
        );
    }
}
