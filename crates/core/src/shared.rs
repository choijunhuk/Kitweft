//! User-reviewed, single-document exchange. No implicit directory uploads.
mod live;
mod merge;
use crate::document::Document;
pub use live::{LiveSession, SyncResult};
pub use merge::{Hunk, Resolution};
use std::{
    fs, io,
    io::Write,
    path::{Component, Path, PathBuf},
};
const LIMIT: u64 = 1024 * 1024;
pub struct Exchange {
    pub relative: PathBuf,
    root: PathBuf,
    folder: PathBuf,
    pub local: String,
    pub remote: Option<String>,
}
pub struct LineDifference {
    pub number: usize,
    pub local: Option<String>,
    pub shared: Option<String>,
}
pub struct Comparison {
    pub changed: usize,
    pub shared_missing: bool,
    pub lines: Vec<LineDifference>,
}
fn line_excerpt(raw: &str, offset: usize) -> String {
    let (body, ending) = if let Some(body) = raw.strip_suffix("\r\n") {
        (body, "CRLF")
    } else if let Some(body) = raw.strip_suffix('\n') {
        (body, "LF")
    } else {
        (raw, "no newline")
    };
    let start = offset.saturating_sub(40);
    let fragment = body.chars().skip(start).take(180).collect::<String>();
    let suffix = if body.chars().count() > start + fragment.chars().count() {
        "…"
    } else {
        ""
    };
    format!(
        "{}{:?}{} [{ending}]",
        if start > 0 { "…" } else { "" },
        fragment,
        suffix
    )
}
fn read(root: &Path, relative: &Path) -> io::Result<String> {
    use std::io::Read;
    let (_, path) = crate::document::checked_path(root, &root.join(relative))?;
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(io::Error::other("Select a regular text file under 1 MiB"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&path)?;
    if !file.metadata()?.is_file() || path.canonicalize()? != path {
        return Err(io::Error::other("Document moved"));
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT || text.contains('\0') {
        return Err(io::Error::other("Binary content is unsupported"));
    }
    Ok(text)
}
fn valid(relative: &Path) -> bool {
    !relative.as_os_str().is_empty()
        && relative.components().all(|c| {
            matches!(c, Component::Normal(_))
                && c.as_os_str().to_str().is_some_and(|s| {
                    !s.starts_with('.')
                        && !s.contains([':', '\\'])
                        && !s.chars().any(char::is_control)
                })
        })
        && matches!(
            relative.extension().and_then(|s| s.to_str()),
            Some(
                "md" | "txt"
                    | "rs"
                    | "py"
                    | "js"
                    | "ts"
                    | "java"
                    | "c"
                    | "cpp"
                    | "h"
                    | "css"
                    | "html"
            )
        )
}
impl Exchange {
    pub fn comparison(&self) -> Comparison {
        let local = self.local.split_inclusive('\n').collect::<Vec<_>>();
        let shared = self
            .remote
            .as_deref()
            .unwrap_or("")
            .split_inclusive('\n')
            .collect::<Vec<_>>();
        let mut result = Comparison {
            changed: 0,
            shared_missing: self.remote.is_none(),
            lines: Vec::new(),
        };
        for i in 0..local.len().max(shared.len()) {
            let a = local.get(i).copied();
            let b = shared.get(i).copied();
            if a == b {
                continue;
            }
            result.changed += 1;
            if result.lines.len() < 100 {
                let offset = a
                    .unwrap_or("")
                    .chars()
                    .zip(b.unwrap_or("").chars())
                    .take_while(|(x, y)| x == y)
                    .count();
                result.lines.push(LineDifference {
                    number: i + 1,
                    local: a.map(|v| line_excerpt(v, offset)),
                    shared: b.map(|v| line_excerpt(v, offset)),
                });
            }
        }
        result
    }
    pub fn same_target(&self, other: &Self) -> bool {
        self.root == other.root && self.folder == other.folder && self.relative == other.relative
    }
    pub fn preview(root: &Path, folder: &Path, relative: &Path) -> io::Result<Self> {
        if !folder.is_absolute() || !valid(relative) {
            return Err(io::Error::other(
                "Use an absolute shared folder and a relative source or document path",
            ));
        }
        let root = root.canonicalize()?;
        let folder = folder.canonicalize()?;
        if root.starts_with(&folder) || folder.starts_with(&root) || !folder.is_dir() {
            return Err(io::Error::other("Choose a separate existing folder"));
        }
        let parent = folder.join(relative).parent().unwrap().to_owned();
        if parent.canonicalize()? != parent {
            return Err(io::Error::other("No redirected folders"));
        }
        let local = read(&root, relative)?;
        let remote = match read(&folder, relative) {
            Ok(v) => Some(v),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            root,
            folder,
            relative: relative.into(),
            local,
            remote,
        })
    }
    fn lock(&self) -> io::Result<fs::File> {
        let path = self.folder.join(&self.relative);
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid target"))?;
        if parent.canonicalize()? != parent {
            return Err(io::Error::other("Shared directory changed"));
        }
        let lock_path = path.with_file_name(format!(
            ".{}.kitweft-lock",
            path.file_name().unwrap().to_string_lossy()
        ));
        if lock_path.is_symlink() {
            return Err(io::Error::other("Unsafe lock path"));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let lock = options.open(lock_path)?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::other("Expected a regular shared lock file"));
        }
        crate::settings_lock(lock)
    }
    pub fn apply(&self, publish: bool) -> io::Result<()> {
        let path = self.folder.join(&self.relative);
        if publish {
            check_publish(&self.root)?;
        }
        let _guard = publish.then(|| self.lock()).transpose()?;
        let now = Self::preview(&self.root, &self.folder, &self.relative)?;
        if now.local != self.local
            || now.remote != self.remote
            || now.root != self.root
            || now.folder != self.folder
        {
            return Err(io::Error::other(
                "Conflict: content changed since preview. Inspect both copies again.",
            ));
        }
        if publish {
            check_publish(&self.root)?;
            if crate::memory::sensitive(&self.local)
                || sensitive_git_path(&self.relative.to_string_lossy().replace('\\', "/"))
            {
                return Err(io::Error::other("Review possible secrets before sharing"));
            }
        }
        if publish && self.remote.is_none() {
            return publish_new(&path, |out| out.write_all(self.local.as_bytes()));
        }
        let shared = self
            .remote
            .as_deref()
            .ok_or_else(|| io::Error::other("No shared copy"))?;
        let (root, before, after) = if publish {
            (&self.folder, shared, self.local.as_str())
        } else {
            (&self.root, self.local.as_str(), shared)
        };
        let file = root.join(&self.relative);
        require_write_access(&file)?;
        let mut doc = Document::open(root, &file)?;
        if doc.text() != before {
            return Err(io::Error::other("Conflict: target changed"));
        }
        doc.save(after)
    }
}
fn require_write_access(file: &Path) -> io::Result<()> {
    // A writable directory alone can allow a rename over a read-only file.
    let metadata = file.symlink_metadata()?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Expected a writable regular document",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(file).map(drop)
}
fn check_publish(root: &Path) -> io::Result<()> {
    use crate::policy::{self, Action};
    policy::check(root, Action::SharedWrite)?;
    policy::check(root, Action::Transfer)
}
pub(crate) fn publish_new(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temp = path.with_file_name(format!(".kitweft-{}-{stamp}.tmp", std::process::id()));
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = write(&mut out)
        .and_then(|_| out.sync_all())
        .and_then(|_| fs::hard_link(&temp, path));
    drop(out);
    let _ = fs::remove_file(temp);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_shows_line_endings_tail_and_absence() {
        let compare = |local: &str, remote: &str| {
            Exchange {
                relative: PathBuf::from("a.txt"),
                root: PathBuf::new(),
                folder: PathBuf::new(),
                local: local.into(),
                remote: Some(remote.into()),
            }
            .comparison()
        };
        let newline = compare("a\nb", "a\nb\n");
        assert_ne!(newline.lines[0].local, newline.lines[0].shared);
        let ending = compare("a\r\n", "a\n");
        assert_ne!(ending.lines[0].local, ending.lines[0].shared);
        let tail = compare(
            &format!("{}a", "x".repeat(300)),
            &format!("{}b", "x".repeat(300)),
        );
        assert_ne!(tail.lines[0].local, tail.lines[0].shared);
        assert!(tail.lines[0].local.as_deref().unwrap().contains('a'));
        assert!(tail.lines[0].shared.as_deref().unwrap().contains('b'));
        let missing = Exchange {
            relative: PathBuf::new(),
            root: PathBuf::new(),
            folder: PathBuf::new(),
            local: String::new(),
            remote: None,
        }
        .comparison();
        assert!(missing.shared_missing);
        let many = compare(&"a\n".repeat(120), &"b\n".repeat(120));
        assert_eq!(many.changed, 120);
        assert_eq!(many.lines.len(), 100);
        let absent = compare("x\n(absent)", "x\n");
        assert!(absent.lines[0].shared.is_none());
    }
    #[test]
    fn failed_publication_leaves_no_partial_file() {
        let root = std::env::temp_dir().join(format!("kw-failed-publish-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("memo.txt");
        let failed = publish_new(&file, |out| {
            out.write_all(b"partial")?;
            Err(io::Error::other("disk full"))
        });
        assert!(failed.is_err());
        assert!(!file.exists());
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn competing_edits_do_not_overwrite_unreviewed_content() {
        let temp = std::env::temp_dir().join(format!("kw-share-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let base = temp.canonicalize().unwrap();
        let local = base.join("one");
        let remote = base.join("two");
        fs::create_dir(&local).unwrap();
        fs::create_dir(&remote).unwrap();
        let name = Path::new("memo.md");
        fs::write(local.join(name), "one").unwrap();
        let preview = || Exchange::preview(&local, &remote, name).unwrap();
        let a = preview();
        assert_eq!(a.comparison().changed, 1);
        assert_eq!(
            a.comparison().lines[0].local.as_deref(),
            Some("\"one\" [no newline]")
        );
        let b = preview();
        a.apply(true).unwrap();
        assert!(b.apply(true).is_err());
        let stale = preview();
        fs::write(remote.join(name), "other").unwrap();
        assert!(stale.apply(true).is_err());
        assert!(stale.apply(false).is_err());
        preview().apply(false).unwrap();
        assert_eq!(read(&local, name).unwrap(), "other");
        for bad in [
            ".env",
            "../secret.txt",
            ".git/config",
            "tokens.pem",
            "/outside.rs",
        ] {
            assert!(!valid(Path::new(bad)))
        }
        fs::remove_dir_all(temp).unwrap();
    }
}

/// Review and publish a fast-forward ref to an existing local bare repository only.
/// This never accepts a URL or invokes a network transport.
pub struct GitExchange {
    pub local: PathBuf,
    pub bare: PathBuf,
    pub branch: String,
    pub commit: String,
    pub previous: Option<String>,
    pub changed_paths: Vec<String>,
    pub commits: usize,
}
fn git_bytes_at(root: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = std::process::Command::new("git")
        .arg("--no-pager")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(crate::native_tool_path(root))
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_KEY_0")
        .env_remove("GIT_CONFIG_VALUE_0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()?;
    if output.stdout.len() > 1024 * 1024 || output.stderr.len() > 4096 {
        return Err(io::Error::other("Git inspection output too large"));
    }
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(output.stdout)
}
fn git_at(root: &Path, args: &[&str]) -> io::Result<String> {
    String::from_utf8(git_bytes_at(root, args)?).map_err(io::Error::other)
}
fn optional_git_config(root: &Path, args: &[&str]) -> io::Result<Option<String>> {
    match git_at(root, args) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.to_string().is_empty() => Ok(None),
        Err(error) => Err(error),
    }
}
pub(crate) fn sensitive_git_path(path: &str) -> bool {
    if path.contains('\\') || path.chars().any(char::is_control) {
        return true;
    }
    path.split('/').any(|part| {
        let part = part.to_ascii_lowercase();
        matches!(
            part.as_str(),
            ".git"
                | ".kitweft"
                | ".omx"
                | ".codex"
                | ".claude"
                | ".env"
                | ".env.local"
                | "secrets"
                | "credentials"
                | "id_rsa"
                | "id_ed25519"
        ) || part.starts_with(".env")
            || part.starts_with("credentials")
            || part.starts_with("secret")
            || part.ends_with(".pem")
            || part.ends_with(".key")
            || part.ends_with(".p12")
    })
}
impl GitExchange {
    pub fn preview(local: &Path, bare: &Path, branch: &str) -> io::Result<Self> {
        if !local.is_absolute()
            || !bare.is_absolute()
            || branch.is_empty()
            || branch.len() > 100
            || !branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
            || branch
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(io::Error::other(
                "Choose absolute local folders and a simple branch name",
            ));
        }
        let local = local.canonicalize()?;
        let bare = bare.canonicalize()?;
        if bare.starts_with(&local) || local.starts_with(&bare) || !bare.is_dir() {
            return Err(io::Error::other(
                "Choose a separate existing bare repository",
            ));
        }
        if git_at(&bare, &["rev-parse", "--is-bare-repository"])?.trim() != "true" {
            return Err(io::Error::other("Destination is not a bare repository"));
        }
        if Path::new(git_at(&local, &["rev-parse", "--show-toplevel"])?.trim()).canonicalize()?
            != local
        {
            return Err(io::Error::other("Select the repository root"));
        }
        if optional_git_config(
            &local,
            &[
                "config",
                "--local",
                "--includes",
                "--get-regexp",
                "^url\\..*\\.(push)?insteadof$",
            ],
        )?
        .is_some()
        {
            return Err(io::Error::other(
                "URL rewriting must be disabled for local exchange",
            ));
        }
        let hooks = bare.join("hooks");
        if hooks.is_symlink() {
            return Err(io::Error::other(
                "Destination hooks directory is redirected",
            ));
        }
        if hooks.is_dir() {
            for entry in fs::read_dir(&hooks)? {
                let name = entry?.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') && !name.ends_with(".sample") {
                    return Err(io::Error::other("Destination has active Git hooks"));
                }
            }
        }
        if hooks.exists() && !hooks.is_dir() {
            return Err(io::Error::other("Destination has active Git hooks"));
        }
        if optional_git_config(
            &bare,
            &["config", "--local", "--includes", "--get", "core.hooksPath"],
        )?
        .is_some()
        {
            return Err(io::Error::other("Destination redirects Git hooks"));
        }
        let reference = format!("refs/heads/{branch}");
        let commit = git_at(&local, &["rev-parse", "--verify", &reference])?
            .trim()
            .to_owned();
        if commit.len() != 40 && commit.len() != 64 {
            return Err(io::Error::other("Invalid commit ID"));
        }
        let previous = git_at(&bare, &["rev-parse", "--verify", &reference])
            .ok()
            .map(|s| s.trim().to_owned());
        if let Some(old) = &previous
            && git_at(&local, &["merge-base", "--is-ancestor", old, &commit]).is_err()
        {
            return Err(io::Error::other(
                "Shared branch is not an ancestor. Resolve divergence first",
            ));
        }
        let remote_refs = git_at(
            &bare,
            &["for-each-ref", "--format=%(objectname)", "refs/heads"],
        )?;
        if remote_refs.lines().count() > 100 {
            return Err(io::Error::other("Too many shared branches to review"));
        }
        let mut excludes = Vec::new();
        for oid in remote_refs.lines() {
            if (oid.len() != 40 && oid.len() != 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(io::Error::other("Invalid shared commit ID"));
            }
            if git_at(&local, &["cat-file", "-e", &format!("{oid}^{{commit}}")]).is_ok() {
                excludes.push(format!("^{oid}"));
                continue;
            }
            let history = git_at(&bare, &["rev-list", "--max-count=1001", oid])?;
            if history.lines().count() > 1000 {
                return Err(io::Error::other(
                    "Shared history too large to compare safely",
                ));
            }
            for ancestor in history.lines() {
                if git_at(
                    &local,
                    &["cat-file", "-e", &format!("{ancestor}^{{commit}}")],
                )
                .is_ok()
                {
                    excludes.push(format!("^{ancestor}"));
                    break;
                }
            }
        }
        let mut args = vec!["rev-list", "--max-count=101", commit.as_str()];
        args.extend(excludes.iter().map(String::as_str));
        let revisions = git_at(&local, &args)?;
        let revisions = revisions.lines().collect::<Vec<_>>();
        if revisions.is_empty() || revisions.len() > 100 {
            return Err(io::Error::other("Review 1 to 100 unpublished commits"));
        }
        let mut paths = std::collections::BTreeSet::new();
        for revision in &revisions {
            let changed = git_bytes_at(
                &local,
                &[
                    "diff-tree",
                    "-z",
                    "-m",
                    "--root",
                    "--no-commit-id",
                    "--name-only",
                    "-r",
                    revision,
                ],
            )?;
            for raw in changed.split(|b| *b == 0).filter(|s| !s.is_empty()) {
                let path = std::str::from_utf8(raw).map_err(io::Error::other)?;
                if sensitive_git_path(path) {
                    return Err(io::Error::other(
                        "Private settings or key path found in commit history",
                    ));
                }
                paths.insert(path.to_owned());
                if paths.len() > 1000 {
                    return Err(io::Error::other("Too many changed paths"));
                }
            }
        }
        Ok(Self {
            local,
            bare,
            branch: branch.into(),
            commit,
            previous,
            changed_paths: paths.into_iter().collect(),
            commits: revisions.len(),
        })
    }
    pub fn publish(&self) -> io::Result<()> {
        check_publish(&self.local)?;
        let fresh = Self::preview(&self.local, &self.bare, &self.branch)?;
        if fresh.commit != self.commit
            || fresh.previous != self.previous
            || fresh.changed_paths != self.changed_paths
            || fresh.commits != self.commits
        {
            return Err(io::Error::other("Git exchange changed since review"));
        }
        let reference = format!("refs/heads/{}", self.branch);
        let lease = format!(
            "--force-with-lease={reference}:{}",
            self.previous.as_deref().unwrap_or("")
        );
        let refspec = format!("{}:{reference}", self.commit);
        let git_bare = crate::native_tool_path(&self.bare);
        let target = git_bare
            .to_str()
            .ok_or_else(|| io::Error::other("Non-UTF8 bare path"))?;
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(crate::native_tool_path(&self.local))
            .args([
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.file.allow=always",
                "push",
                "--no-verify",
                "--no-follow-tags",
                "--recurse-submodules=no",
                &lease,
                "--",
                target,
                &refspec,
            ])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_KEY_0")
            .env_remove("GIT_CONFIG_VALUE_0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                "Local Git exchange failed or branch changed",
            ));
        }
        if git_at(&self.bare, &["rev-parse", "--verify", &reference])?.trim() != self.commit {
            return Err(io::Error::other("Local Git exchange result uncertain"));
        }
        Ok(())
    }
}
#[cfg(test)]
mod git_exchange_tests {
    use super::*;
    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(crate::native_tool_path(root))
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_CONFIG_COUNT", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    #[test]
    fn local_bare_exchange_requires_review_and_refuses_private_history() {
        let base = std::env::temp_dir().join(format!(
            "kw-git-share-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let local = base.join("work");
        let bare = base.join("shared.git");
        std::fs::create_dir(&local).unwrap();
        std::fs::create_dir(&bare).unwrap();
        git(&local, &["init", "-q", "-b", "share"]);
        git(&bare, &["init", "-q", "--bare"]);
        git(&local, &["config", "user.name", "Fixture"]);
        git(&local, &["config", "user.email", "fixture@example.invalid"]);
        std::fs::write(local.join("a.txt"), "one").unwrap();
        git(&local, &["add", "a.txt"]);
        git(&local, &["commit", "-qm", "first"]);
        git(&local, &["config", "push.followTags", "true"]);
        git(&local, &["tag", "-a", "v1", "-m", "fixture tag"]);
        let first = GitExchange::preview(&local, &bare, "share").unwrap();
        assert_eq!(first.changed_paths, ["a.txt"]);
        first.publish().unwrap();
        for key in [
            "url.file:///tmp/other.git.insteadOf",
            "url.file:///tmp/other.git.pushInsteadOf",
        ] {
            git(
                &local,
                &[
                    "config",
                    "--local",
                    key,
                    crate::native_tool_path(&bare).to_str().unwrap(),
                ],
            );
            assert!(
                GitExchange::preview(&local, &bare, "share").is_err(),
                "{key}"
            );
            git(&local, &["config", "--local", "--unset", key]);
        }
        assert!(git_at(&bare, &["rev-parse", "--verify", "refs/tags/v1"]).is_err());
        git(&local, &["checkout", "-q", "-b", "feature"]);
        for n in 0..2 {
            std::fs::write(local.join("feature.txt"), n.to_string()).unwrap();
            git(&local, &["add", "feature.txt"]);
            git(&local, &["commit", "-qm", "feature"]);
        }
        assert_eq!(
            GitExchange::preview(&local, &bare, "feature")
                .unwrap()
                .commits,
            2
        );
        git(&local, &["checkout", "-q", "share"]);
        assert_eq!(
            git_at(&bare, &["rev-parse", "refs/heads/share"])
                .unwrap()
                .trim(),
            first.commit
        );
        std::fs::write(local.join("a.txt"), "two").unwrap();
        git(&local, &["commit", "-qam", "second"]);
        let stale = GitExchange::preview(&local, &bare, "share").unwrap();
        git(
            &bare,
            &[
                "fetch",
                crate::native_tool_path(&local).to_str().unwrap(),
                &format!("{}:refs/heads/share", stale.commit),
            ],
        );
        assert!(stale.publish().is_err());
        let included = base.join("included-config");
        std::fs::write(&included, "[core]\n\thooksPath = /tmp/not-allowed\n").unwrap();
        git(
            &bare,
            &[
                "config",
                "--local",
                "include.path",
                crate::native_tool_path(&included).to_str().unwrap(),
            ],
        );
        assert!(GitExchange::preview(&local, &bare, "share").is_err());
        git(&bare, &["config", "--local", "--unset", "include.path"]);
        let tree = git_at(&bare, &["rev-parse", "refs/heads/share^{tree}"]).unwrap();
        let colleague = std::process::Command::new("git")
            .arg("-C")
            .arg(&bare)
            .args([
                "commit-tree",
                tree.trim(),
                "-p",
                &stale.commit,
                "-m",
                "colleague",
            ])
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(colleague.status.success());
        let colleague = String::from_utf8(colleague.stdout).unwrap();
        git(&bare, &["update-ref", "refs/heads/main", colleague.trim()]);
        git(&bare, &["update-ref", "-d", "refs/heads/share"]);
        git(&local, &["checkout", "-q", "-b", "feature2"]);
        std::fs::write(local.join("feature2.txt"), "new").unwrap();
        git(&local, &["add", "feature2.txt"]);
        git(&local, &["commit", "-qm", "feature2"]);
        let second = GitExchange::preview(&local, &bare, "feature2").unwrap();
        assert_eq!(second.commits, 1);
        assert_eq!(second.changed_paths, ["feature2.txt"]);
        git(&local, &["checkout", "-q", "share"]);
        std::fs::create_dir(local.join(".kitweft")).unwrap();
        std::fs::write(local.join(".kitweft/private.txt"), "private").unwrap();
        git(&local, &["add", ".kitweft/private.txt"]);
        git(&local, &["commit", "-qm", "private"]);
        assert!(GitExchange::preview(&local, &bare, "share").is_err());
        std::fs::remove_dir_all(base).unwrap();
    }
}
