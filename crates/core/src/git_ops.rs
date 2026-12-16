//! Reviewed local Git operations. No remote contact, force option, or repository hook runs.
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IgnoreReview {
    pub original: Option<Vec<u8>>,
    pub proposed: Vec<u8>,
}

pub fn review_ignore(root: &Path, proposed: &str) -> Result<IgnoreReview, String> {
    if proposed.len() > 256 * 1024 || proposed.contains('\0') {
        return Err(".gitignore exceeds 256 KiB or contains NUL".into());
    }
    git(
        root,
        &[OsStr::new("rev-parse"), OsStr::new("--show-toplevel")],
    )?;
    let path = root.join(".gitignore");
    let original = match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= 256 * 1024 => {
            Some(fs::read(&path).map_err(|e| e.to_string())?)
        }
        Ok(_) => return Err(".gitignore is not a small regular file".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    Ok(IgnoreReview {
        original,
        proposed: proposed.as_bytes().to_vec(),
    })
}

pub fn apply_ignore(root: &Path, review: &IgnoreReview) -> Result<(), String> {
    let current = review_ignore(
        root,
        std::str::from_utf8(&review.proposed).map_err(|e| e.to_string())?,
    )?;
    if current.original != review.original || current.proposed != review.proposed {
        return Err(".gitignore changed. Review again".into());
    }
    let path = root.join(".gitignore");
    let temp = root.join(format!(".gitignore.kitweft-{}.tmp", std::process::id()));
    let result = (|| {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        file.write_all(&review.proposed)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        let latest = review_ignore(
            root,
            std::str::from_utf8(&review.proposed).map_err(|e| e.to_string())?,
        )?;
        if latest.original != review.original {
            return Err(".gitignore changed. Review again".into());
        }
        fs::rename(&temp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn lfs_status(root: &Path) -> Result<String, String> {
    let tracked = git(root, &[OsStr::new("ls-files"), OsStr::new("-z")])?;
    let paths: Vec<_> = tracked
        .split(|byte| *byte == 0)
        .filter(|p| !p.is_empty())
        .collect();
    if paths.len() > 500 {
        return Err("LFS scan exceeds 500 tracked files".into());
    }
    let mut args = vec![
        OsStr::new("check-attr"),
        OsStr::new("-z"),
        OsStr::new("filter"),
        OsStr::new("--"),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        args.extend(paths.iter().map(|path| OsStr::from_bytes(path)));
    }
    #[cfg(not(unix))]
    let owned: Vec<String> = paths
        .iter()
        .map(|path| String::from_utf8(path.to_vec()).map_err(|_| "Invalid Git path encoding"))
        .collect::<Result<_, _>>()?;
    #[cfg(not(unix))]
    args.extend(owned.iter().map(OsStr::new));
    let attributes = git(root, &args)?;
    let mut fields = attributes.split(|byte| *byte == 0);
    let mut count = 0;
    while let (Some(_path), Some(attribute), Some(value)) =
        (fields.next(), fields.next(), fields.next())
    {
        if attribute == b"filter" && value == b"lfs" {
            count += 1;
        }
    }
    let installed = text(root, &["lfs", "version"]).ok().is_some();
    Ok(format!(
        "LFS {} · {count} tracked paths",
        if installed {
            "installed"
        } else {
            "unavailable"
        }
    ))
}

const LIMIT: usize = 512 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge(String),
    Rebase(String),
    CherryPick(String),
    DeleteBranch(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub operation: Operation,
    pub branch: String,
    pub head: String,
    pub target: String,
    pub target_head: String,
    pub summary: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Ready,
    Merge,
    Rebase,
    CherryPick,
    Conflict,
}

fn capture<R: Read + Send + 'static>(mut stream: R) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stream
            .by_ref()
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .and_then(|_| io::copy(&mut stream, &mut io::sink()).map(|_| bytes));
        let _ = tx.send(result);
    });
    rx
}
#[cfg(unix)]
fn exited(child: &std::process::Child) -> Result<bool, String> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    if unsafe {
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    } < 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(unsafe { info.si_pid() } != 0)
}
#[cfg(not(unix))]
fn exited(child: &mut std::process::Child) -> Result<bool, String> {
    Ok(child.try_wait().map_err(|e| e.to_string())?.is_some())
}
fn git(root: &Path, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    git_with_limit(root, args, Duration::from_secs(20))
}
fn git_with_limit(root: &Path, args: &[&OsStr], timeout: Duration) -> Result<Vec<u8>, String> {
    if !root.join(".git").exists() {
        return Err("Select a Git repository root".into());
    }
    let mut command = Command::new("git");
    command
        .args(["--no-pager", "-c", "core.fsmonitor=false", "-C"])
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let out = capture(child.stdout.take().ok_or("Git stdout unavailable")?);
    let err = capture(child.stderr.take().ok_or("Git stderr unavailable")?);
    let until = Instant::now() + timeout;
    let status = loop {
        #[cfg(unix)]
        let done = exited(&child)?;
        #[cfg(not(unix))]
        let done = exited(&mut child)?;
        if done {
            break child.wait().map_err(|e| e.to_string())?;
        }
        if Instant::now() >= until {
            #[cfg(unix)]
            {
                let group = -(child.id() as i32);
                unsafe {
                    libc::kill(group, libc::SIGTERM);
                }
                let grace = Instant::now() + Duration::from_secs(2);
                while Instant::now() < grace && !exited(&child)? {
                    std::thread::sleep(Duration::from_millis(20));
                }
                // The leader is still unreaped, so the private process-group ID cannot be reused.
                unsafe {
                    libc::kill(group, libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err("Git timed out after graceful termination. Inspect repository state before retrying".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stdout = out
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Git output remained open")?
        .map_err(|e| e.to_string())?;
    let stderr = err
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Git error output remained open")?
        .map_err(|e| e.to_string())?;
    if stdout.len() > LIMIT || stderr.len() > LIMIT {
        return Err("Git output exceeds 512 KiB".into());
    }
    if !status.success() {
        return Err(String::from_utf8_lossy(&stderr).chars().take(800).collect());
    }
    Ok(stdout)
}
fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    String::from_utf8(git(root, &args.iter().map(OsStr::new).collect::<Vec<_>>())?)
        .map_err(|_| "Git metadata is not UTF-8".into())
}
fn modify(root: &Path, args: &[&str]) -> Result<String, String> {
    String::from_utf8(git_with_limit(
        root,
        &args.iter().map(OsStr::new).collect::<Vec<_>>(),
        Duration::from_secs(300),
    )?)
    .map_err(|_| "Git output is not UTF-8".into())
}
fn git_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let path = text(root, &["rev-parse", "--git-path", name])?;
    let path = Path::new(path.trim());
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    })
}
pub(crate) fn hook_guard(root: &Path) -> Result<(), String> {
    if text(root, &["config", "--bool", "--get", "commit.gpgsign"])
        .unwrap_or_default()
        .trim()
        == "true"
    {
        return Err("Commit signing is enabled. Complete this operation in Git CLI".into());
    }
    let location = git_path(root, "hooks")?;
    for name in [
        "pre-merge-commit",
        "post-merge",
        "pre-rebase",
        "post-rewrite",
        "pre-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "post-checkout",
        "reference-transaction",
        "pre-auto-gc",
        "post-index-change",
    ] {
        if location.join(name).is_file() {
            return Err(
                "Repository hooks are configured. Complete this operation in Git CLI".into(),
            );
        }
    }
    Ok(())
}
fn branch(root: &Path) -> Result<String, String> {
    Ok(text(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])?
        .trim()
        .into())
}
fn head(root: &Path) -> Result<String, String> {
    Ok(text(root, &["rev-parse", "--verify", "HEAD"])?
        .trim()
        .into())
}
fn clean(root: &Path) -> Result<(), String> {
    crate::git::require_visible_index(root)?;
    let args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]
    .map(OsStr::new);
    if !git(root, &args)?.is_empty() {
        return Err("Commit or set aside current changes first".into());
    }
    Ok(())
}
fn local_target(root: &Path, name: &str) -> Result<String, String> {
    if name.is_empty() || name.starts_with('-') || name.contains(['\n', '\r', '\0']) {
        return Err("Choose a local branch".into());
    }
    let refname = format!("refs/heads/{name}");
    text(root, &["check-ref-format", &refname])?;
    let id = text(
        root,
        &["rev-parse", "--verify", &format!("{refname}^{{commit}}")],
    )?;
    Ok(id.trim().to_owned())
}
fn commit_target(root: &Path, id: &str) -> Result<String, String> {
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Select a full commit ID".into());
    }
    Ok(text(
        root,
        &["rev-parse", "--verify", &format!("{id}^{{commit}}")],
    )?
    .trim()
    .to_owned())
}
pub fn progress(root: &Path) -> Result<Progress, String> {
    let mut operation = Progress::Ready;
    if git_path(root, "MERGE_HEAD")?.exists() {
        operation = Progress::Merge
    }
    if git_path(root, "CHERRY_PICK_HEAD")?.exists() {
        operation = Progress::CherryPick
    }
    if git_path(root, "rebase-merge")?.exists() || git_path(root, "rebase-apply")?.exists() {
        operation = Progress::Rebase
    }
    match git(root, &[OsStr::new("ls-files"), OsStr::new("-u")]) {
        Ok(bytes) if !bytes.is_empty() => operation = Progress::Conflict,
        Err(error) if operation == Progress::Ready => return Err(error),
        _ => {}
    }
    Ok(operation)
}
fn ignored_overlap(root: &Path, operation: &Operation, target: &str) -> Result<(), String> {
    if matches!(operation, Operation::DeleteBranch(_)) {
        return Ok(());
    }
    let source = if matches!(operation, Operation::CherryPick(_)) {
        let base = format!("{target}^1");
        if text(root, &["rev-parse", "--verify", &base]).is_ok() {
            git(
                root,
                &[
                    OsStr::new("diff"),
                    OsStr::new("--name-only"),
                    OsStr::new("-z"),
                    OsStr::new(&base),
                    OsStr::new(target),
                ],
            )?
        } else {
            git(
                root,
                &[
                    OsStr::new("ls-tree"),
                    OsStr::new("-r"),
                    OsStr::new("--name-only"),
                    OsStr::new("-z"),
                    OsStr::new(target),
                ],
            )?
        }
    } else {
        git(
            root,
            &[
                OsStr::new("ls-tree"),
                OsStr::new("-r"),
                OsStr::new("--name-only"),
                OsStr::new("-z"),
                OsStr::new(target),
            ],
        )?
    };
    for bytes in source.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(OsStr::from_bytes(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(
            String::from_utf8(bytes.to_vec()).map_err(|_| "Invalid Git path encoding")?,
        );
        if root.join(&path).symlink_metadata().is_ok()
            && git(
                root,
                &[
                    OsStr::new("ls-files"),
                    OsStr::new("--error-unmatch"),
                    OsStr::new("--"),
                    path.as_os_str(),
                ],
            )
            .is_err()
            && git(
                root,
                &[
                    OsStr::new("check-ignore"),
                    OsStr::new("--no-index"),
                    OsStr::new("-q"),
                    OsStr::new("--"),
                    path.as_os_str(),
                ],
            )
            .is_ok()
        {
            return Err(format!(
                "Ignored file {} would overlap this operation",
                path.display()
            ));
        }
    }
    Ok(())
}

pub fn review(root: &Path, operation: Operation) -> Result<Review, String> {
    if progress(root)? != Progress::Ready {
        return Err("Finish the current Git operation first".into());
    }
    hook_guard(root)?;
    clean(root)?;
    let branch = branch(root)?;
    let head = head(root)?;
    let target = match &operation {
        Operation::Merge(name) | Operation::Rebase(name) | Operation::DeleteBranch(name) => {
            name.clone()
        }
        Operation::CherryPick(id) => id.clone(),
    };
    let target_head = match &operation {
        Operation::CherryPick(id) => commit_target(root, id)?,
        _ => local_target(root, &target)?,
    };
    if target_head == head && !matches!(operation, Operation::DeleteBranch(_)) {
        return Err("Target and HEAD are identical".into());
    }
    if matches!(operation, Operation::DeleteBranch(_)) && target == branch {
        return Err("Cannot delete the checked out branch".into());
    }
    ignored_overlap(root, &operation, &target_head)?;
    let base = match operation {
        Operation::Merge(_) => format!("{head}...{target_head}"),
        Operation::Rebase(_) => format!("{target_head}...{head}"),
        Operation::CherryPick(_) => format!("{target_head}^1"),
        Operation::DeleteBranch(_) => String::new(),
    };
    let summary = if matches!(operation, Operation::DeleteBranch(_)) {
        String::new()
    } else if matches!(operation, Operation::CherryPick(_))
        && text(root, &["rev-parse", "--verify", &base]).is_err()
    {
        text(root, &["show", "--stat", "--format=", &target_head])?
    } else if matches!(operation, Operation::CherryPick(_)) {
        text(
            root,
            &["diff", "--stat", "--no-ext-diff", &base, &target_head],
        )?
    } else {
        text(root, &["diff", "--stat", "--no-ext-diff", &base])?
    };
    Ok(Review {
        operation,
        branch,
        head,
        target,
        target_head,
        summary,
    })
}
pub fn begin(root: &Path, expected: &Review) -> Result<String, String> {
    if review(root, expected.operation.clone())? != *expected {
        return Err("Branch, HEAD or target changed. Review again".into());
    }
    let result = match &expected.operation {
        Operation::Merge(_) => modify(
            root,
            &[
                "merge",
                "--no-commit",
                "--no-ff",
                "--no-overwrite-ignore",
                "--no-edit",
                &expected.target_head,
            ],
        ),
        Operation::Rebase(_) => modify(
            root,
            &[
                "rebase",
                "--no-autostash",
                "--no-verify",
                &expected.target_head,
            ],
        ),
        Operation::CherryPick(_) => {
            modify(root, &["cherry-pick", "--no-edit", &expected.target_head])
        }
        Operation::DeleteBranch(_) => text(root, &["branch", "-d", &expected.target]),
    };
    result.map(|output| output.chars().take(800).collect())
}
pub fn continue_operation(root: &Path) -> Result<String, String> {
    hook_guard(root)?;
    if progress(root)? == Progress::Conflict {
        return Err("Resolve and stage conflict files first".into());
    }
    let result = match progress(root)? {
        Progress::Merge => modify(root, &["merge", "--continue"]),
        Progress::Rebase => modify(root, &["rebase", "--continue"]),
        Progress::CherryPick => modify(root, &["cherry-pick", "--continue"]),
        _ => return Err("No operation to continue".into()),
    };
    result.map(|output| output.chars().take(800).collect())
}
pub fn abort(root: &Path) -> Result<String, String> {
    hook_guard(root)?;
    let op = progress(root)?;
    let result = match op {
        Progress::Merge | Progress::Conflict if git_path(root, "MERGE_HEAD")?.exists() => {
            modify(root, &["merge", "--abort"])
        }
        Progress::Rebase | Progress::Conflict
            if git_path(root, "rebase-merge")?.exists()
                || git_path(root, "rebase-apply")?.exists() =>
        {
            modify(root, &["rebase", "--abort"])
        }
        Progress::CherryPick | Progress::Conflict
            if git_path(root, "CHERRY_PICK_HEAD")?.exists() =>
        {
            modify(root, &["cherry-pick", "--abort"])
        }
        _ => return Err("No operation to abort".into()),
    };
    result.map(|output| output.chars().take(800).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Repo(PathBuf);
    impl Repo {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "kitweft-ops-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            let repo = Self(root);
            for args in [
                &["init", "-q"][..],
                &["config", "user.name", "Test"][..],
                &["config", "user.email", "test@example.invalid"][..],
                &["config", "commit.gpgsign", "false"][..],
                &["config", "core.autocrlf", "false"][..],
            ] {
                repo.run(args);
            }
            repo
        }
        fn run(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(&self.0)
                .args(args)
                .env("GIT_TERMINAL_PROMPT", "0")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().into()
        }
        fn file(&self, content: &str) {
            fs::write(self.0.join("a.txt"), content).unwrap()
        }
        fn commit(&self, msg: &str) {
            self.run(&["add", "a.txt"]);
            self.run(&["commit", "-qm", msg]);
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn ignore_requires_matching_review_and_lfs_reads_attributes() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let initial = review_ignore(&repo.0, "target/\n").unwrap();
        apply_ignore(&repo.0, &initial).unwrap();
        assert_eq!(
            fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
            "target/\n"
        );
        let stale = review_ignore(&repo.0, "target/\ncache/\n").unwrap();
        fs::write(repo.0.join(".gitignore"), "user edit\n").unwrap();
        assert!(apply_ignore(&repo.0, &stale).is_err());
        assert_eq!(
            fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
            "user edit\n"
        );
        fs::write(
            repo.0.join(".gitattributes"),
            "a.txt filter=lfs diff=lfs merge=lfs -text\n",
        )
        .unwrap();
        assert!(lfs_status(&repo.0).unwrap().contains("1 tracked paths"));
    }
    #[test]
    fn merge_review_conflict_continue_and_abort() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["switch", "-c", "topic"]);
        repo.file("topic\n");
        repo.commit("topic");
        repo.run(&["switch", &main]);
        repo.file("main\n");
        repo.commit("main");
        let planned = review(&repo.0, Operation::Merge("topic".into())).unwrap();
        repo.run(&["update-index", "--skip-worktree", "a.txt"]);
        repo.file("private changes");
        assert!(begin(&repo.0, &planned).is_err());
        assert_eq!(progress(&repo.0).unwrap(), Progress::Ready);
        assert_eq!(
            fs::read_to_string(repo.0.join("a.txt")).unwrap(),
            "private changes"
        );
        repo.run(&["update-index", "--no-skip-worktree", "a.txt"]);
        repo.file("main\n");
        assert!(begin(&repo.0, &planned).is_err());
        assert_eq!(progress(&repo.0).unwrap(), Progress::Conflict);
        assert!(continue_operation(&repo.0).is_err());
        abort(&repo.0).unwrap();
        assert_eq!(progress(&repo.0).unwrap(), Progress::Ready);
        assert_eq!(fs::read_to_string(repo.0.join("a.txt")).unwrap(), "main\n");
    }
    #[test]
    fn merge_continue_writes_merge_commit() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["switch", "-c", "feature"]);
        fs::write(repo.0.join("feature.txt"), "feature").unwrap();
        repo.run(&["add", "feature.txt"]);
        repo.run(&["commit", "-qm", "feature"]);
        repo.run(&["switch", &main]);
        fs::write(repo.0.join("main.txt"), "main").unwrap();
        repo.run(&["add", "main.txt"]);
        repo.run(&["commit", "-qm", "main"]);
        let plan = review(&repo.0, Operation::Merge("feature".into())).unwrap();
        begin(&repo.0, &plan).unwrap();
        assert_eq!(progress(&repo.0).unwrap(), Progress::Merge);
        continue_operation(&repo.0).unwrap();
        assert_eq!(progress(&repo.0).unwrap(), Progress::Ready);
        assert_eq!(
            repo.run(&["rev-list", "--parents", "-n", "1", "HEAD"])
                .split_whitespace()
                .count(),
            3
        );
    }
    #[test]
    fn rebase_conflict_aborts_to_original_branch() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["switch", "-c", "topic"]);
        repo.file("topic\n");
        repo.commit("topic");
        let before = head(&repo.0).unwrap();
        repo.run(&["switch", &main]);
        repo.file("main\n");
        repo.commit("main");
        repo.run(&["switch", "topic"]);
        let plan = review(&repo.0, Operation::Rebase(main.clone())).unwrap();
        assert!(begin(&repo.0, &plan).is_err());
        assert_eq!(progress(&repo.0).unwrap(), Progress::Conflict);
        abort(&repo.0).unwrap();
        assert_eq!(branch(&repo.0).unwrap(), "topic");
        assert_eq!(head(&repo.0).unwrap(), before);
    }
    #[test]
    fn cherry_pick_creates_one_commit_without_changing_other_branch() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["switch", "-c", "topic"]);
        fs::write(repo.0.join("topic.txt"), "data").unwrap();
        repo.run(&["add", "topic.txt"]);
        repo.run(&["commit", "-qm", "topic"]);
        let target = head(&repo.0).unwrap();
        repo.run(&["switch", &main]);
        fs::write(repo.0.join("main.txt"), "main").unwrap();
        repo.run(&["add", "main.txt"]);
        repo.run(&["commit", "-qm", "main"]);
        let plan = review(&repo.0, Operation::CherryPick(target.clone())).unwrap();
        assert!(plan.summary.contains("topic.txt"));
        assert!(!plan.summary.contains("main.txt"));
        begin(&repo.0, &plan).unwrap();
        assert_eq!(progress(&repo.0).unwrap(), Progress::Ready);
        assert_eq!(
            fs::read_to_string(repo.0.join("topic.txt")).unwrap(),
            "data"
        );
        assert_eq!(repo.run(&["rev-parse", "topic"]), target);
        assert_ne!(head(&repo.0).unwrap(), target);
    }
    #[test]
    fn ignored_local_file_survives_cherry_pick() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["switch", "-c", "topic"]);
        fs::write(repo.0.join("private.cfg"), "tracked").unwrap();
        repo.run(&["add", "private.cfg"]);
        repo.run(&["commit", "-qm", "topic"]);
        let target = head(&repo.0).unwrap();
        repo.run(&["switch", &main]);
        fs::write(repo.0.join(".git/info/exclude"), "private.cfg\n").unwrap();
        fs::write(repo.0.join("private.cfg"), "user data").unwrap();
        assert!(review(&repo.0, Operation::CherryPick(target)).is_err());
        assert_eq!(
            fs::read_to_string(repo.0.join("private.cfg")).unwrap(),
            "user data"
        );
    }
    #[cfg(unix)]
    #[test]
    fn configured_reference_hook_is_never_run() {
        use std::os::unix::fs::PermissionsExt;
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        repo.run(&["branch", "topic"]);
        let hook = repo.0.join(".git/hooks/reference-transaction");
        fs::write(
            &hook,
            format!(
                "#!/bin/sh\necho ran > '{}'\n",
                repo.0.join("hook-marker").display()
            ),
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(review(&repo.0, Operation::DeleteBranch("topic".into())).is_err());
        assert!(!repo.0.join("hook-marker").exists());
    }
    #[test]
    fn branch_delete_rejects_unmerged_and_dirty() {
        let repo = Repo::new();
        repo.file("base\n");
        repo.commit("base");
        let main = branch(&repo.0).unwrap();
        repo.run(&["branch", "topic"]);
        let planned = review(&repo.0, Operation::DeleteBranch("topic".into())).unwrap();
        repo.file("dirty\n");
        assert!(begin(&repo.0, &planned).is_err());
        repo.file("base\n");
        begin(&repo.0, &planned).unwrap();
        repo.run(&["switch", "-c", "unmerged"]);
        repo.file("new\n");
        repo.commit("new");
        repo.run(&["switch", &main]);
        let planned = review(&repo.0, Operation::DeleteBranch("unmerged".into())).unwrap();
        assert!(begin(&repo.0, &planned).is_err());
        assert!(
            repo.run(&["branch", "--list", "unmerged"])
                .contains("unmerged")
        );
    }
}
