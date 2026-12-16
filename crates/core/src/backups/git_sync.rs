//! One parentless commit per snapshot, isolated from the user's working tree and index.
use super::*;
use crate::policy::{self, Action};
use std::process::{Command, Stdio};

struct Scratch {
    path: PathBuf,
    github: Option<PathBuf>,
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl Scratch {
    fn new(settings: &Path, remote: &str, github: Option<PathBuf>) -> io::Result<Self> {
        let remote_path = crate::native_tool_path(Path::new(remote));
        let remote = remote_path.to_str().unwrap_or(remote);
        let path = backup_dir(settings)?.join(format!(".sync-{}", unique()?));
        fs::create_dir(&path)?;
        let repo = Self { path, github };
        repo.git(&["init", "--bare", "--template=", "."])?;
        repo.git(&["remote", "add", "origin", remote])?;
        for args in [
            &["remote", "get-url", "origin"][..],
            &["remote", "get-url", "--push", "origin"][..],
        ] {
            if repo.line(args)? != remote {
                return Err(io::Error::other(
                    "Git URL rewriting is not permitted for backups",
                ));
            }
        }
        Ok(repo)
    }
    fn git(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        let mut cmd = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                cmd.env_remove(key);
            }
        }
        cmd.env_remove("SSH_ASKPASS").env("GH_PROMPT_DISABLED", "1");
        if let Some(gh) = &self.github {
            cmd.env("KITWEFT_GH_EXECUTABLE",gh).env("GH_HOST","github.com")
                .args(["-c",r#"credential.https://github.com.helper=!"$KITWEFT_GH_EXECUTABLE" auth git-credential"#]);
        } else {
            // Ignore implicit .netrc credentials when anonymous transfer was selected.
            cmd.env("HOME", &self.path).env("USERPROFILE", &self.path);
        }
        cmd.current_dir(crate::native_tool_path(&self.path))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env(
                "GIT_ALLOW_PROTOCOL",
                if cfg!(test) { "file" } else { "https" },
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "--no-pager",
                "--no-replace-objects",
                "-c",
                "core.hooksPath=disabled-hooks",
                "-c",
                "http.followRedirects=false",
                "-c",
                "fetch.fsckObjects=true",
                "-c",
                "user.name=Kitweft",
                "-c",
                "user.email=backup@kitweft.invalid",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let bytes = crate::remote::run_command(
            "git",
            cmd,
            std::time::Duration::from_secs(45),
            MAX_SNAPSHOT + 1,
        )
        .map_err(|_| {
            io::Error::other(format!(
                "Git {} failed. Verify the repository before retrying.",
                args[0]
            ))
        })?;
        if bytes.len() as u64 > MAX_SNAPSHOT {
            return Err(io::Error::other("Git snapshot too large"));
        }
        Ok(bytes)
    }
    fn line(&self, args: &[&str]) -> io::Result<String> {
        let bytes = self.git(args)?;
        Ok(std::str::from_utf8(&bytes)
            .map_err(io::Error::other)?
            .trim_end()
            .to_owned())
    }
    fn read(&self, reference: &str) -> io::Result<Option<Vec<u8>>> {
        let found = self.line(&["ls-remote", "--refs", "origin", reference])?;
        if found.is_empty() {
            return Ok(None);
        }
        let (oid, name) = found
            .split_once('\t')
            .ok_or_else(|| io::Error::other("Invalid Git response"))?;
        if name != reference || oid.len() != 40 || !oid.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(io::Error::other("Expected one SHA-1 Git reference"));
        }
        self.git(&[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
            "origin",
            reference,
        ])?;
        if self.line(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"])? != oid {
            return Err(io::Error::other("Remote changed during fetch"));
        }
        let tree = self.line(&["ls-tree", oid])?;
        if tree.lines().count() != 1
            || !tree.starts_with("100644 blob ")
            || !tree.ends_with("\tsnapshot.json")
        {
            return Err(io::Error::other("Unexpected Git backup tree"));
        }
        let blob = format!("{oid}:snapshot.json");
        if self
            .line(&["cat-file", "-s", &blob])?
            .parse::<u64>()
            .map_or(true, |n| n > MAX_SNAPSHOT)
        {
            return Err(io::Error::other("Invalid Git snapshot size"));
        }
        self.git(&["cat-file", "blob", &blob]).map(Some)
    }
    fn publish(&self, reference: &str, data: &[u8]) -> io::Result<()> {
        write_private(&self.path.join("snapshot.json"), data)?;
        let blob = self.line(&["hash-object", "-w", "--no-filters", "snapshot.json"])?;
        self.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},snapshot.json"),
        ])?;
        let tree = self.line(&["write-tree"])?;
        let commit = self.line(&["commit-tree", &tree, "-m", "Kitweft settings snapshot"])?;
        self.git(&[
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "origin",
            &format!("{commit}:{reference}"),
        ])?;
        Ok(())
    }
}

pub(super) fn exchange(
    root: &Path,
    settings: &Path,
    remote: &str,
    id: &str,
    upload: Option<&[u8]>,
    authenticated: bool,
) -> io::Result<String> {
    let reference = format!("refs/heads/kitweft-backups/{id}");
    let local = backup_dir(settings)?;
    if let Some(data) = upload {
        require_shared(data, id)?;
        if read_snapshot(&local, id)? != data {
            return Err(io::Error::other("Backup changed after review"));
        }
    }
    policy::check(root, Action::RemoteAccess)?;
    let github = if authenticated {
        crate::remote::github_slug(remote).map_err(io::Error::other)?;
        policy::check(root, Action::Secret)?;
        policy::check(root, Action::Transfer)?;
        Some(crate::remote::gh_executable(root).map_err(io::Error::other)?)
    } else {
        None
    };
    let repo = Scratch::new(settings, remote, github)?;
    let existing = repo.read(&reference)?;
    if let Some(data) = upload {
        if let Some(bytes) = existing {
            if data != bytes {
                return Err(io::Error::other(
                    "Git snapshot conflict. No changes pushed.",
                ));
            }
        } else {
            for action in [Action::RemoteAccess, Action::Transfer, Action::RemoteWrite] {
                policy::check(root, action)?;
            }
            repo.publish(&reference, data)?;
            if repo.read(&reference)?.as_deref() != Some(data) {
                return Err(io::Error::other(
                    "Git readback failed. Verify destination before retrying.",
                ));
            }
        }
        return Ok(format!("Verified Git snapshot {id}"));
    }
    let bytes = existing.ok_or_else(|| io::Error::other("Remote snapshot not found"))?;
    import_shared(settings, id, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn git_round_trip_is_isolated_and_rejects_divergent_snapshot() {
        let root = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let remote = root.join("archive.git");
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-q", "--template="])
                .arg(crate::native_tool_path(&remote))
                .status()
                .unwrap()
                .success()
        );
        fs::write(a.join("groups.json"), r#"{"a":"team"}"#).unwrap();
        fs::write(b.join("groups.json"), "{}").unwrap();
        let id = create_shareable(&a).unwrap().id;
        let data = read_snapshot(&backup_dir(&a).unwrap(), &id).unwrap();
        let run = |settings: &Path, input: Option<&[u8]>| {
            exchange(
                &root,
                settings,
                crate::native_tool_path(&remote).to_str().unwrap(),
                &id,
                input,
                false,
            )
        };
        run(&a, Some(&data)).unwrap();
        run(&a, Some(&data)).unwrap();
        run(&b, None).unwrap();
        assert_eq!(
            read_snapshot(&imported_dir(&b).unwrap(), &id).unwrap(),
            data
        );
        assert_eq!(fs::read(b.join("groups.json")).unwrap(), b"{}");
        let mut other: Value = serde_json::from_slice(&data).unwrap();
        other["created_ms"] = json!(42);
        let other = serialized(&other).unwrap();
        fs::write(snapshot_path(&a, &id).unwrap(), &other).unwrap();
        assert!(run(&a, Some(&other)).is_err());
        run(&b, None).unwrap();
        assert_eq!(fs::read_dir(backup_dir(&a).unwrap()).unwrap().count(), 1);
        assert!(!root.join(".git").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
