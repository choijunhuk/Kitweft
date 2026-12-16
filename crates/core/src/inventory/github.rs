//! Only inert Markdown at an explicit commit can enter the managed library.
use super::{Library, Package, io};
use crate::{policy, remote};

pub struct Review {
    root: std::path::PathBuf,
    package: Package,
    text: String,
}
impl Review {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn package(&self) -> &Package {
        &self.package
    }
}

fn endpoint(url: &str) -> io::Result<(String, &str, &str)> {
    let invalid =
        || io::Error::other("Use https://github.com/owner/repo/blob/<40-digit commit>/path.md");
    let mut parts = url
        .strip_prefix("https://github.com/")
        .ok_or_else(invalid)?
        .splitn(5, '/');
    let (Some(owner), Some(repo), Some("blob"), Some(sha), Some(path)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(invalid());
    };
    let slug = format!("github.com/{owner}/{repo}");
    if url.len() > 200
        || remote::github_slug(&format!("https://{slug}")).as_ref() != Ok(&slug)
        || sha.len() != 40
        || !sha.bytes().all(|b| b.is_ascii_hexdigit())
        || !path.to_ascii_lowercase().ends_with(".md")
        || path.split('/').any(|s| {
            s.is_empty()
                || s == "."
                || s == ".."
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        || crate::shared::sensitive_git_path(path)
        || crate::memory::sensitive(url)
    {
        return Err(invalid());
    }
    Ok((format!("repos/{owner}/{repo}/git"), sha, path))
}

fn oid(value: &serde_json::Value) -> io::Result<&str> {
    value
        .as_str()
        .filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| io::Error::other("Invalid Git object ID"))
}

fn blob(tree: &serde_json::Value, path: &str) -> io::Result<(String, usize)> {
    let invalid = || io::Error::other("Expected one regular Markdown file in a complete Git tree");
    let [entry] = tree["files"].as_array().ok_or_else(invalid)?.as_slice() else {
        return Err(invalid());
    };
    if tree["truncated"] != false
        || entry["path"] != path
        || entry["type"] != "blob"
        || entry["mode"] != "100644"
    {
        return Err(invalid());
    }
    let size = entry["size"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= 128 * 1024)
        .ok_or_else(invalid)?;
    Ok((oid(&entry["sha"])?.into(), size as usize))
}

impl Library {
    pub fn review_github(&self, package: Package) -> io::Result<Review> {
        self.review_from(package, |(api, sha, path)| {
            let metadata = |url: String, filter: &str| -> io::Result<serde_json::Value> {
                let data = remote::github_read(&self.root, &url, false, Some(filter))?;
                serde_json::from_slice(&data).map_err(io::Error::other)
            };
            let commit = metadata(format!("{api}/commits/{sha}"), "{sha,tree:.tree.sha}")?;
            if !oid(&commit["sha"])?.eq_ignore_ascii_case(sha) {
                return Err(io::Error::other("Unexpected commit"));
            }
            let tree = oid(&commit["tree"])?;
            let filter = format!(r#"{{truncated,files:[.tree[] | select(.path == "{path}")]}}"#);
            let listing = metadata(format!("{api}/trees/{tree}?recursive=1"), &filter)?;
            let (id, size) = blob(&listing, path)?;
            let data = remote::release_read(&self.root, &format!("{api}/blobs/{id}"), true)?;
            if data.len() != size {
                return Err(io::Error::other("Git blob size mismatch"));
            }
            Ok(data)
        })
    }
    fn review_from(
        &self,
        package: Package,
        read: impl FnOnce((String, &str, &str)) -> io::Result<Vec<u8>>,
    ) -> io::Result<Review> {
        let url = endpoint(&package.source)?;
        self.path(&package.kind, &package.name, package.role.as_deref())?;
        if !super::library_name(&package.version) || package.version.len() > 40 {
            return Err(io::Error::other("Invalid package version"));
        }
        policy::check(&self.root, policy::Action::RemoteAccess)?;
        let bytes = read(url)?;
        policy::check(&self.root, policy::Action::RemoteAccess)?;
        let text =
            String::from_utf8(bytes).map_err(|_| io::Error::other("Expected UTF-8 Markdown"))?;
        if text.len() > 128 * 1024
            || text.trim().is_empty()
            || text
                .chars()
                .any(|c| (c.is_control() && !matches!(c, '\r' | '\n' | '\t')) || matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{e0000}'..='\u{e007f}'))
            || crate::memory::sensitive(&text)
        {
            return Err(io::Error::other(
                "Empty, oversized, sensitive or non-text Markdown",
            ));
        }
        Ok(Review {
            root: self.root.clone(),
            package,
            text,
        })
    }
    pub fn install_github(&self, review: &Review, package: &Package) -> io::Result<()> {
        if self.root != review.root || &review.package != package {
            return Err(io::Error::other("Project or package changed. Review again"));
        }
        self.store(package, review.text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_symlinks_executable_and_truncated_trees() {
        let mut tree = serde_json::json!({"truncated":false,"files":[{"path":"demo.md","type":"blob","mode":"100644","sha":"c".repeat(40),"size":12}]});
        assert_eq!(blob(&tree, "demo.md").unwrap().1, 12);
        assert!(blob(&tree, "other.md").is_err());
        tree["truncated"] = true.into();
        assert!(blob(&tree, "demo.md").is_err());
        tree["truncated"] = false.into();
        for mode in ["120000", "100755", "160000"] {
            tree["files"][0]["mode"] = mode.into();
            assert!(blob(&tree, "demo.md").is_err());
        }
    }
    #[test]
    fn github_pins_source_scope_and_reviewed_bytes() {
        let sha = "a".repeat(40);
        let url = format!("https://github.com/org/repo/blob/{sha}/skills/demo/SKILL.md");
        for bad in [
            url.replace(&sha, "main"),
            url.replace("org/", "../"),
            url.replace("/demo/", "/%2e%2e/"),
            url.replace("/demo/", "/.env/"),
            url.replace("github.com", "github.com@other.invalid"),
            format!("{url}?ref=main"),
            url.replace(".md", ".sh"),
        ] {
            assert!(endpoint(&bad).is_err(), "{bad}")
        }
        let root = std::env::temp_dir().join(format!("kitweft-gh-lib-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let lib = Library::at(&root.join("lib"), &root).unwrap();
        let mut pkg = Package {
            kind: crate::inventory::Kind::Skill,
            name: "demo".into(),
            version: "1".into(),
            role: Some("Tester".into()),
            source: url,
            current: false,
        };
        for bad in [
            vec![0xff],
            vec![b'a'; 128 * 1024 + 1],
            b"github_pat_example".to_vec(),
            "hidden\u{202e}command".as_bytes().to_vec(),
        ] {
            assert!(lib.review_from(pkg.clone(), |_| Ok(bad)).is_err());
        }
        let review = lib
            .review_from(pkg.clone(), |(api, id, path)| {
                assert_eq!(api, "repos/org/repo/git");
                assert_eq!(id, sha);
                assert_eq!(path, "skills/demo/SKILL.md");
                Ok("한글".as_bytes().to_vec())
            })
            .unwrap();
        pkg.role = None;
        assert!(lib.install_github(&review, &pkg).is_err());
        assert!(lib.search("").unwrap().is_empty());
        lib.install_github(&review, review.package()).unwrap();
        assert_eq!(
            lib.reviewed_text(&pkg.kind, "demo", Some("Tester"))
                .unwrap(),
            "한글"
        );
        assert_eq!(lib.search("").unwrap()[0].source, pkg.source);
        assert!(lib.install_github(&review, review.package()).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
