//! Repository-local commit identity. Never reads global credentials or changes login.
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub struct Review {
    config: PathBuf,
    before: Vec<u8>,
    name: String,
    email: String,
}

impl Review {
    pub fn identity(&self) -> (&str, &str) {
        (&self.name, &self.email)
    }
}

fn config_path(root: &Path) -> io::Result<PathBuf> {
    let dir = root.canonicalize()?.join(".git");
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(
            "Edit the author in the main checkout. All linked worktrees share this setting.",
        ));
    }
    Ok(dir.join("config"))
}

fn snapshot(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(io::Error::other(
            "Expected a regular Git config up to 1 MiB",
        ));
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 1024 * 1024 {
        return Err(io::Error::other("Git config grew during review"));
    }
    Ok(data)
}

pub fn review(root: &Path, name: &str, email: &str) -> io::Result<Review> {
    let (name, email) = (name.trim(), email.trim());
    if [name, email].iter().any(|s| {
        s.is_empty() || s.len() > 254 || s.contains(['<', '>']) || s.chars().any(char::is_control)
    }) || email.chars().any(char::is_whitespace)
        || !email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
    {
        return Err(io::Error::other(
            "Enter a name and email without angle brackets or control characters",
        ));
    }
    let config = config_path(root)?;
    Ok(Review {
        before: snapshot(&config)?,
        config,
        name: name.into(),
        email: email.into(),
    })
}

pub fn apply(root: &Path, review: Review) -> io::Result<()> {
    let config = config_path(root)?;
    if config != review.config {
        return Err(io::Error::other("Repository changed"));
    }
    let lock = config.with_extension("lock");
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&lock).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(
                e.kind(),
                "Git configuration is locked. Retry when the other operation finishes.",
            )
        } else {
            e
        }
    })?;
    let write = || -> io::Result<()> {
        if snapshot(&config)? != review.before {
            return Err(io::Error::other("Configuration changed. Review again."));
        }
        file.write_all(&review.before)?;
        file.sync_all()?;
        drop(file);
        for (key, value) in [("user.name", review.name), ("user.email", review.email)] {
            let status = Command::new("git")
                .current_dir(crate::native_tool_path(root))
                .args(["config", "--no-includes", "--file"])
                .arg(crate::native_tool_path(&lock))
                .args(["--", key, &value])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()?;
            if !status.success() {
                return Err(io::Error::other(
                    "Git rejected the local identity. Check for duplicate values.",
                ));
            }
        }
        fs::set_permissions(&lock, config.metadata()?.permissions())?;
        if snapshot(&config)? != review.before {
            return Err(io::Error::other("Configuration changed. Review again."));
        }
        fs::rename(&lock, &config)
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(lock);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_edits_are_reviewed_together_and_respect_existing_locks() {
        let root = std::env::temp_dir().join(format!("kitweft-author-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| {
            Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap()
        };
        assert!(git(&["init", "-q"]).status.success());
        let preview = || review(&root, "홍 길동", "local@example.invalid").unwrap();
        let original = preview();
        assert!(
            git(&["config", "--local", "test.keep", "yes"])
                .status
                .success()
        );
        assert!(apply(&root, original).is_err());
        let path = root.join(".git/config.lock");
        fs::write(&path, "busy").unwrap();
        assert_eq!(
            apply(&root, preview()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "busy");
        fs::remove_file(&path).unwrap();
        assert!(review(&root, "a\nb", "x@y").is_err());
        apply(&root, preview()).unwrap();
        for (key, value) in [
            ("user.name", "홍 길동"),
            ("user.email", "local@example.invalid"),
            ("test.keep", "yes"),
        ] {
            assert_eq!(
                String::from_utf8(git(&["config", "--local", key]).stdout)
                    .unwrap()
                    .trim(),
                value
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}
