//! On-demand Git history. Stash apply retains its source entry for recovery.
use std::{
    ffi::OsStr,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

fn read_pipe<R: Read + Send + 'static>(mut pipe: R) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut body = Vec::new();
        let result = pipe
            .by_ref()
            .take(MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut body)
            .and_then(|_| io::copy(&mut pipe, &mut io::sink()).map(|_| body));
        let _ = tx.send(result);
    });
    rx
}

fn git(root: &Path, args: &[&OsStr]) -> Result<Vec<u8>, String> {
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
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let out = read_pipe(child.stdout.take().ok_or("Git stdout unavailable")?);
    let err = read_pipe(child.stderr.take().ok_or("Git stderr unavailable")?);
    let deadline = Instant::now() + TIMEOUT;
    let code = loop {
        if let Some(code) = child.try_wait().map_err(|e| e.to_string())? {
            break code;
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err("Git operation timed out. Check the repository before retrying".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let data = out
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Git output remained open")?
        .map_err(|e| e.to_string())?;
    let errors = err
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Git error output remained open")?
        .map_err(|e| e.to_string())?;
    if data.len() > MAX_OUTPUT || errors.len() > MAX_OUTPUT {
        return Err("Git history output exceeds 2 MiB".into());
    }
    if !code.success() {
        return Err(String::from_utf8_lossy(&errors)
            .trim()
            .chars()
            .take(500)
            .collect());
    }
    Ok(data)
}
fn display(root: &Path, args: &[&str]) -> Result<String, String> {
    git(root, &args.iter().map(OsStr::new).collect::<Vec<_>>())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}
fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    String::from_utf8(git(root, &args.iter().map(OsStr::new).collect::<Vec<_>>())?)
        .map_err(|_| "Git output is not UTF-8".into())
}
fn oid(value: &str) -> Result<(), String> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("Expected a full commit ID".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub parents: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub id: String,
    pub subject: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub id: String,
}
#[derive(Clone, Debug)]
pub struct Overview {
    pub graph: String,
    pub commits: Vec<Commit>,
    pub stashes: Vec<Stash>,
    pub tags: Vec<Tag>,
    pub conflict: bool,
}

pub fn load(root: &Path) -> Result<Overview, String> {
    let has_head = !text(root, &["rev-parse", "--revs-only", "HEAD^{commit}"])?
        .trim()
        .is_empty();
    let graph = if has_head {
        display(
            root,
            &[
                "log",
                "--graph",
                "--oneline",
                "--decorate=short",
                "--max-count=80",
            ],
        )?
    } else {
        String::new()
    };
    let records = if has_head {
        display(
            root,
            &[
                "log",
                "--max-count=80",
                "--date=short",
                "--format=%H%x00%P%x00%an%x00%ad%x00%s%x00",
            ],
        )?
    } else {
        String::new()
    };
    let commits = records
        .lines()
        .map(|line| {
            let parts = line.split('\0').collect::<Vec<_>>();
            (parts.len() >= 5).then(|| Commit {
                id: parts[0].into(),
                parents: parts[1].into(),
                author: parts[2].into(),
                date: parts[3].into(),
                subject: parts[4].into(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("Invalid Git log")?;
    let stashes = display(
        root,
        &["stash", "list", "--format=%H%x00%gs%x00", "--max-count=80"],
    )?
    .lines()
    .map(|line| {
        let (id, subject) = line.split_once('\0').ok_or("Invalid Git stash entry")?;
        oid(id)?;
        Ok::<_, String>(Stash {
            id: id.into(),
            subject: subject.trim_end_matches('\0').into(),
        })
    })
    .collect::<Result<Vec<_>, _>>()?;
    let tags = display(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)%00%(objectname)%00",
            "refs/tags",
        ],
    )?
    .lines()
    .filter_map(|line| {
        let mut parts = line.split('\0');
        Some(Tag {
            name: parts.next()?.into(),
            id: parts.next()?.into(),
        })
    })
    .collect();
    let conflict = !git(root, &[OsStr::new("ls-files"), OsStr::new("-u")])?.is_empty();
    Ok(Overview {
        graph,
        commits,
        stashes,
        tags,
        conflict,
    })
}

pub fn commit_detail(root: &Path, id: &str) -> Result<String, String> {
    oid(id)?;
    display(
        root,
        &[
            "show",
            "--format=fuller",
            "--stat",
            "--patch",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            id,
            "--",
        ],
    )
}

pub fn stash_detail(root: &Path, id: &str) -> Result<String, String> {
    oid(id)?;
    if !load(root)?.stashes.iter().any(|s| s.id == id) {
        return Err("Stash changed. Refresh first".into());
    }
    display(
        root,
        &[
            "stash",
            "show",
            "--stat",
            "--patch",
            "--include-untracked",
            id,
        ],
    )
}

pub fn create_tag(root: &Path, name: &str, id: &str) -> Result<(), String> {
    oid(id)?;
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Err("Invalid tag name".into());
    }
    let full = format!("refs/tags/{name}");
    text(root, &["check-ref-format", &full])?;
    let state = load(root)?;
    if !state.commits.iter().any(|commit| commit.id == id) {
        return Err("Select a loaded commit".into());
    }
    if state.tags.iter().any(|tag| tag.name == name) {
        return Err("Tag already exists".into());
    }
    text(root, &["tag", "--", name, id])?;
    Ok(())
}

fn touched_paths(root: &Path, id: &str) -> Result<Vec<std::path::PathBuf>, String> {
    fn parse(bytes: Vec<u8>) -> Result<Vec<std::path::PathBuf>, String> {
        bytes
            .split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|b| {
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    Ok(std::path::PathBuf::from(OsStr::from_bytes(b)))
                }
                #[cfg(not(unix))]
                {
                    String::from_utf8(b.to_vec())
                        .map(std::path::PathBuf::from)
                        .map_err(|_| "Non-UTF8 stash path".into())
                }
            })
            .collect()
    }
    let base = format!("{id}^1");
    let mut paths = parse(git(
        root,
        &[
            OsStr::new("diff"),
            OsStr::new("--name-only"),
            OsStr::new("-z"),
            OsStr::new(&base),
            OsStr::new(id),
        ],
    )?)?;
    let third = format!("{id}^3");
    if git(
        root,
        &[
            OsStr::new("rev-parse"),
            OsStr::new("--verify"),
            OsStr::new(&third),
        ],
    )
    .is_ok()
    {
        paths.extend(parse(git(
            root,
            &[
                OsStr::new("ls-tree"),
                OsStr::new("-r"),
                OsStr::new("--name-only"),
                OsStr::new("-z"),
                OsStr::new(&third),
            ],
        )?)?);
    }
    Ok(paths)
}

#[derive(Clone, PartialEq, Eq)]
pub struct StashReview {
    previous: String,
    root: std::path::PathBuf,
    head: String,
    branch: String,
    index: String,
    pub staged: String,
    pub unstaged: String,
}

pub fn review_stash(root: &Path) -> Result<StashReview, String> {
    crate::git::require_visible_index(root)?;
    crate::git_ops::hook_guard(root)?;
    if crate::git_ops::progress(root)? != crate::git_ops::Progress::Ready {
        return Err("Finish the Git operation first".into());
    }
    if !text(root, &["ls-files", "--killed", "-z"])?.is_empty() {
        return Err("Move untracked files blocking tracked paths before stashing.".into());
    }
    let status = text(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--no-renames",
            "--ignore-submodules=none",
            "--untracked-files=no",
            "-z",
        ],
    )?;
    if status
        .split_terminator('\0')
        .any(|record| record.split(' ').nth(2) != Some("N..."))
    {
        return Err("Review submodule changes separately before stashing.".into());
    }
    let head = text(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let branch = text(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let index = text(root, &["write-tree"])?;
    let mut args = vec![
        "diff",
        "--binary",
        "--full-index",
        "--no-textconv",
        "--no-ext-diff",
        "--no-renames",
        "--ignore-submodules=none",
    ];
    let unstaged = text(root, &args)?;
    args.extend(["--cached", "HEAD"]);
    let staged = text(root, &args)?;
    if staged.is_empty() && unstaged.is_empty() {
        return Err("No tracked changes to stash".into());
    }
    // A staged deletion can leave an untracked replacement at the original path.
    let deleted = text(
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--diff-filter=D",
            "-z",
            "HEAD",
        ],
    )?;
    for path in deleted.split_terminator('\0') {
        if !matches!(root.join(path).symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound)
        {
            return Err("Move the replacement at the staged deletion before stashing".into());
        }
    }
    Ok(StashReview {
        previous: text(root, &["stash", "list", "-1", "--format=%H"])?,
        root: root.canonicalize().map_err(|e| e.to_string())?,
        head,
        branch,
        index,
        staged,
        unstaged,
    })
}

pub fn create_stash(root: &Path, review: &StashReview) -> Result<String, String> {
    if review_stash(root)? != *review {
        return Err("Tracked changes moved. Review the stash again.".into());
    }
    push_stash(root, review)
        .map_err(|e| format!("Check stash history and local files before retrying. {e}"))
}

fn push_stash(root: &Path, review: &StashReview) -> Result<String, String> {
    text(
        root,
        &[
            "stash",
            "push",
            "--no-keep-index",
            "-m",
            "Kitweft tracked changes",
        ],
    )?;
    let id = text(root, &["rev-parse", "--verify", "refs/stash"])?;
    let id = id.trim();
    oid(id)?;
    if id == review.previous.trim()
        || text(root, &["rev-parse", &format!("{id}^1")])? != review.head
        || text(root, &["rev-parse", &format!("{id}^2^{{tree}}")])? != review.index
        || !text(
            root,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=no",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty()
    {
        return Err(
            "Stash may have been created. Inspect history and local changes before retrying."
                .into(),
        );
    }
    Ok(id.to_owned())
}

pub fn apply_stash(root: &Path, id: &str) -> Result<(), String> {
    oid(id)?;
    crate::git::require_visible_index(root)?;
    let overview = load(root)?;
    if overview.conflict {
        return Err("Resolve index conflicts first".into());
    }
    if !overview.stashes.iter().any(|stash| stash.id == id) {
        return Err("Stash changed. Refresh first".into());
    }
    if !git(
        root,
        &[
            OsStr::new("status"),
            OsStr::new("--porcelain=v1"),
            OsStr::new("-z"),
            OsStr::new("--untracked-files=all"),
            OsStr::new("--ignore-submodules=none"),
        ],
    )?
    .is_empty()
    {
        return Err("Save or commit all current changes before applying a stash".into());
    }
    for path in touched_paths(root, id)? {
        let target = root.join(&path);
        if target.symlink_metadata().is_ok() {
            let ignored = git(
                root,
                &[
                    OsStr::new("check-ignore"),
                    OsStr::new("--no-index"),
                    OsStr::new("-q"),
                    OsStr::new("--"),
                    path.as_os_str(),
                ],
            )
            .is_ok();
            if ignored {
                return Err(format!(
                    "Ignored file {} overlaps this stash",
                    path.display()
                ));
            }
        }
    }
    // The stash ref is retained. A failed apply may leave conflicts for manual review.
    text(root, &["stash", "apply", "--index", id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Repo(PathBuf);
    impl Repo {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "kitweft-history-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            for args in [
                &["init", "-q"][..],
                &["config", "user.name", "Test"][..],
                &["config", "user.email", "test@example.invalid"][..],
                &["config", "commit.gpgsign", "false"][..],
                &["config", "core.autocrlf", "false"][..],
            ] {
                let out = Command::new("git")
                    .arg("-C")
                    .arg(&dir)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            Repo(dir)
        }
        fn call(&self, args: &[&str]) -> String {
            text(&self.0, args).unwrap()
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
    #[test]
    fn empty_repository_has_no_history() {
        let repo = Repo::new();
        let state = load(&repo.0).unwrap();
        assert!(state.commits.is_empty() && state.stashes.is_empty() && state.tags.is_empty());
    }
    #[test]
    fn binary_patch_is_displayed_lossily() {
        let repo = Repo::new();
        fs::write(repo.0.join("a.txt"), b"abc\n").unwrap();
        repo.call(&["add", "a.txt"]);
        repo.call(&["commit", "-qm", "base"]);
        fs::write(repo.0.join("a.txt"), b"ab\xb0\n").unwrap();
        repo.call(&["add", "a.txt"]);
        repo.call(&["commit", "-qm", "binary edit"]);
        let id = load(&repo.0).unwrap().commits[0].id.clone();
        assert!(commit_detail(&repo.0, &id).unwrap().contains("binary edit"));
    }
    #[test]
    fn stash_with_ignored_file_refuses_conflicting_restore() {
        let repo = Repo::new();
        fs::write(repo.0.join("a.txt"), "base\n").unwrap();
        repo.call(&["add", "a.txt"]);
        repo.call(&["commit", "-qm", "base"]);
        fs::write(repo.0.join(".git/info/exclude"), "private.cfg\n").unwrap();
        fs::write(repo.0.join("private.cfg"), "stored").unwrap();
        repo.call(&["stash", "push", "--all", "-m", "ignored"]);
        fs::write(repo.0.join("private.cfg"), "user data").unwrap();
        let stash = load(&repo.0).unwrap().stashes[0].id.clone();
        assert!(apply_stash(&repo.0, &stash).is_err());
        assert_eq!(
            fs::read_to_string(repo.0.join("private.cfg")).unwrap(),
            "user data"
        );
        assert_eq!(load(&repo.0).unwrap().stashes[0].id, stash);
    }
    #[test]
    fn failed_stash_apply_keeps_stash_and_exposes_conflict() {
        let repo = Repo::new();
        let file = repo.0.join("a.txt");
        fs::write(&file, "base\n").unwrap();
        repo.call(&["add", "a.txt"]);
        repo.call(&["commit", "-qm", "base"]);
        fs::write(&file, "stash\n").unwrap();
        repo.call(&["stash", "push", "-m", "keep"]);
        fs::write(&file, "new head\n").unwrap();
        repo.call(&["add", "a.txt"]);
        repo.call(&["commit", "-qm", "other"]);
        let stash = load(&repo.0).unwrap().stashes[0].id.clone();
        assert!(apply_stash(&repo.0, &stash).is_err());
        let now = load(&repo.0).unwrap();
        assert!(now.conflict);
        assert_eq!(now.stashes[0].id, stash);
    }
    #[test]
    fn stash_does_not_replace_a_directory_with_ignored_contents() {
        let repo = Repo::new();
        let path = repo.0.join("tracked");
        fs::write(&path, "base").unwrap();
        repo.call(&["add", "."]);
        repo.call(&["commit", "-qm", "base"]);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("keep"), "private").unwrap();
        fs::write(repo.0.join(".git/info/exclude"), "tracked/\n").unwrap();
        assert!(review_stash(&repo.0).is_err());
        assert_eq!(fs::read_to_string(path.join("keep")).unwrap(), "private");
        assert!(load(&repo.0).unwrap().stashes.is_empty());
    }
    #[test]
    fn reviewed_stash_preserves_index_and_rejects_changed_inputs() {
        let repo = Repo::new();
        let path = repo.0.join("file name");
        fs::write(&path, "base").unwrap();
        repo.call(&["add", "."]);
        repo.call(&["commit", "-qm", "base"]);
        assert!(review_stash(&repo.0).is_err());
        fs::write(&path, "staged").unwrap();
        repo.call(&["add", "."]);
        fs::write(&path, "draft").unwrap();
        let extra = repo.0.join("untracked");
        fs::write(&extra, "keep").unwrap();
        let review = review_stash(&repo.0).unwrap();
        assert!(review.staged.contains("+staged") && review.unstaged.contains("+draft"));
        assert!(load(&repo.0).unwrap().stashes.is_empty());
        fs::write(&path, "changed").unwrap();
        assert!(create_stash(&repo.0, &review).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
        assert!(load(&repo.0).unwrap().stashes.is_empty());
        let id = create_stash(&repo.0, &review_stash(&repo.0).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "base");
        assert_eq!(fs::read_to_string(&extra).unwrap(), "keep");
        fs::remove_file(&extra).unwrap();
        apply_stash(&repo.0, &id).unwrap();
        assert_eq!(repo.call(&["show", ":file name"]), "staged");
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
        repo.call(&["rm", "--cached", "-f", "file name"]);
        assert!(review_stash(&repo.0).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
    }
    #[test]
    fn history_and_stash_are_readable_and_restore_keeps_stash() {
        let r = Repo::new();
        let file = r.0.join("note.txt");
        fs::write(&file, "base\n").unwrap();
        r.call(&["add", "note.txt"]);
        r.call(&["commit", "-qm", "base"]);
        fs::write(&file, "saved\n").unwrap();
        r.call(&["stash", "push", "-m", "saved work"]);
        let state = load(&r.0).unwrap();
        assert_eq!(state.commits.len(), 1);
        assert_eq!(state.stashes.len(), 1);
        let stash = &state.stashes[0];
        assert!(stash_detail(&r.0, &stash.id).unwrap().contains("saved"));
        let commit = &state.commits[0];
        assert!(commit_detail(&r.0, &commit.id).unwrap().contains("base"));
        create_tag(&r.0, "v1", &commit.id).unwrap();
        assert_eq!(load(&r.0).unwrap().tags[0].name, "v1");
        assert!(create_tag(&r.0, "v1", &commit.id).is_err());
        fs::write(&file, "user draft\n").unwrap();
        assert!(apply_stash(&r.0, &stash.id).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "user draft\n");
        fs::write(&file, "base\n").unwrap();
        fs::create_dir(r.0.join("target")).unwrap();
        fs::write(r.0.join("target/temp"), "cache").unwrap();
        fs::write(r.0.join(".git/info/exclude"), "target/\n").unwrap();
        apply_stash(&r.0, &stash.id).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "saved\n");
        assert_eq!(load(&r.0).unwrap().stashes[0].id, stash.id);
    }
}
