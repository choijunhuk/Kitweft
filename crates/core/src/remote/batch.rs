//! Explicit ordered GitHub clone and fetch reviews. No implicit network action.
use super::{clone_repo, fetch, git, github_slug, origin_url};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneTarget {
    pub origin: String,
    pub destination: PathBuf,
    pub parent: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchTarget {
    pub root: PathBuf,
    pub origin: String,
    pub head: String,
    pub git_dir: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneReview {
    pub targets: Vec<CloneTarget>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchReview {
    pub targets: Vec<FetchTarget>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchReport {
    pub completed: Vec<PathBuf>,
    pub stopped_at: Option<PathBuf>,
    pub reason: Option<String>,
}
fn clean_origin(value: &str) -> Result<String, String> {
    if value.trim() != value
        || value.chars().any(char::is_control)
        || value.contains('@') && value.starts_with("https://")
    {
        return Err("Invalid GitHub origin".into());
    }
    github_slug(value)?;
    Ok(value.to_owned())
}
fn clone_target(origin: &str, destination: &Path) -> Result<CloneTarget, String> {
    let origin = clean_origin(origin)?;
    if !destination.is_absolute()
        || destination.file_name().is_none()
        || destination.exists()
        || destination.symlink_metadata().is_ok()
    {
        return Err("Clone destination must be a new absolute path".into());
    }
    let parent = destination
        .parent()
        .ok_or("Missing clone parent")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !parent.is_dir() {
        return Err("Clone parent unavailable".into());
    }
    let name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Clone folder name must be UTF-8")?;
    Ok(CloneTarget {
        origin,
        destination: parent.join(name),
        parent,
    })
}
pub fn review_clones(items: &[(String, PathBuf)]) -> Result<CloneReview, String> {
    if items.is_empty() || items.len() > 16 {
        return Err("Choose 1 to 16 clones".into());
    }
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for (origin, destination) in items {
        let target = clone_target(origin, destination)?;
        let name = target
            .destination
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        if !seen.insert((target.parent.clone(), name)) {
            return Err("Duplicate clone destination".into());
        }
        targets.push(target)
    }
    Ok(CloneReview { targets })
}
fn fetch_target(root: &Path) -> Result<FetchTarget, String> {
    if !root.is_absolute() {
        return Err("Fetch path must be absolute".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let toplevel = PathBuf::from(git(&root, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if toplevel != root {
        return Err("Select the repository root".into());
    }
    let origin = origin_url(&root)?;
    clean_origin(&origin)?;
    Ok(FetchTarget {
        head: git(&root, &["rev-parse", "--verify", "HEAD"]).unwrap_or_default(),
        git_dir: git(&root, &["rev-parse", "--absolute-git-dir"])?,
        root,
        origin,
    })
}
pub fn review_fetches(roots: &[PathBuf]) -> Result<FetchReview, String> {
    if roots.is_empty() || roots.len() > 16 {
        return Err("Choose 1 to 16 local clones".into());
    }
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for root in roots {
        let target = fetch_target(root)?;
        if !seen.insert(target.root.clone()) {
            return Err("Duplicate local clone".into());
        }
        targets.push(target)
    }
    Ok(FetchReview { targets })
}
fn run_clones_with(
    review: &CloneReview,
    mut execute: impl FnMut(&str, &Path) -> Result<String, String>,
) -> BatchReport {
    let mut report = BatchReport {
        completed: vec![],
        stopped_at: None,
        reason: None,
    };
    for target in &review.targets {
        let result = clone_target(&target.origin, &target.destination).and_then(|current| {
            if current == *target {
                execute(&target.origin, &target.destination)
            } else {
                Err("Clone path changed. Review again".into())
            }
        });
        match result {
            Ok(_) => report.completed.push(target.destination.clone()),
            Err(e) => {
                report.stopped_at = Some(target.destination.clone());
                report.reason = Some(e);
                break;
            }
        }
    }
    report
}
pub fn run_clones(review: &CloneReview) -> BatchReport {
    run_clones_with(review, clone_repo)
}
fn run_fetches_with(
    review: &FetchReview,
    mut execute: impl FnMut(&Path) -> Result<String, String>,
) -> BatchReport {
    let mut report = BatchReport {
        completed: vec![],
        stopped_at: None,
        reason: None,
    };
    for target in &review.targets {
        let result = fetch_target(&target.root).and_then(|current| {
            if current == *target {
                execute(&target.root)
            } else {
                Err("Repository changed. Review again".into())
            }
        });
        match result {
            Ok(_) => report.completed.push(target.root.clone()),
            Err(e) => {
                report.stopped_at = Some(target.root.clone());
                report.reason = Some(e);
                break;
            }
        }
    }
    report
}
pub fn run_fetches(review: &FetchReview) -> BatchReport {
    run_fetches_with(review, fetch)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    fn git_local(root: &Path, args: &[&str]) {
        let result = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    #[test]
    fn clone_batch_rechecks_and_stops_without_overwriting() {
        let base = std::env::temp_dir().join(format!("kw-clone-batch-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let one = base.join("one");
        let two = base.join("two");
        let review = review_clones(&[
            ("https://github.com/a/one.git".into(), one.clone()),
            ("git@github.com:a/two.git".into(), two.clone()),
        ])
        .unwrap();
        let mut calls = Vec::new();
        let result = run_clones_with(&review, |_, path| {
            calls.push(path.to_owned());
            fs::create_dir(path).map_err(|e| e.to_string())?;
            Ok(String::new())
        });
        assert_eq!(calls, vec![one.clone(), two.clone()]);
        assert_eq!(result.completed.len(), 2);
        let again = run_clones_with(&review, |_, _| panic!("must not clone"));
        assert_eq!(again.stopped_at, Some(one));
        assert!(
            !review_clones(&[("https://secret@github.com/a/b.git".into(), base.join("bad"))])
                .is_ok()
        );
        assert!(
            review_clones(&[
                ("https://github.com/a/Repo".into(), base.join("Repo")),
                ("https://github.com/b/repo".into(), base.join("repo"))
            ])
            .is_err()
        );
        assert!(
            review_clones(&[("https://github.com/a/.github".into(), base.join(".github"))]).is_ok()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&base, base.join("alias")).unwrap();
            let review = review_clones(&[(
                "https://github.com/a/three".into(),
                base.join("alias/three"),
            )])
            .unwrap();
            assert_eq!(review.targets[0].destination, base.join("three"));
        }
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn fetch_batch_rechecks_origin_and_order_without_network() {
        assert!(review_fetches(&[PathBuf::from("relative")]).is_err());
        let base = std::env::temp_dir().join(format!("kw-fetch-batch-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        for root in [&a, &b] {
            git_local(root, &["init", "-q"]);
            git_local(root, &["config", "user.name", "Test"]);
            git_local(root, &["config", "user.email", "test@example.invalid"]);
            fs::write(root.join("file"), "ok").unwrap();
            git_local(root, &["add", "file"]);
            git_local(root, &["commit", "-qm", "initial"]);
            git_local(
                root,
                &["remote", "add", "origin", "https://github.com/a/b.git"],
            );
        }
        let review = review_fetches(&[a.clone(), b.clone()]).unwrap();
        let mut calls = Vec::new();
        let done = run_fetches_with(&review, |root| {
            calls.push(root.to_owned());
            Ok(String::new())
        });
        assert_eq!(done.completed, vec![a.clone(), b.clone()]);
        assert_eq!(calls, vec![a.clone(), b.clone()]);
        git_local(
            &b,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/a/changed.git",
            ],
        );
        let stopped = run_fetches_with(&review, |_| Ok(String::new()));
        assert_eq!(stopped.completed, vec![a]);
        assert_eq!(stopped.stopped_at, Some(b));
        fs::remove_dir_all(base).unwrap();
    }
}
