use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Check PATH without starting Git or reading repository configuration.
pub fn installed(root: &Path) -> bool {
    executable(root).is_some()
}

fn executable(root: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    crate::environment::find_tool(&root, "git", &std::env::var_os("PATH")?)
}

pub(crate) fn require_visible_index(root: &Path) -> Result<(), String> {
    // -v lowercases assume-unchanged entries. S denotes skip-worktree.
    let rows = run_bytes(root, &["ls-files", "-v", "-z"])?;
    if rows
        .split(|&b| b == 0)
        .any(|row| !row.is_empty() && !row.starts_with(b"H "))
    {
        return Err("Cannot verify tracked files. Check skip-worktree, sparse checkout, assume-unchanged and unresolved index entries.".into());
    }
    Ok(())
}

fn run_bytes<S: AsRef<OsStr>>(root: &Path, args: &[S]) -> Result<Vec<u8>, String> {
    // A selected repository must be opened explicitly before any Git command runs.
    if !root.join(".git").exists() {
        return Err("Git repository root is not selected".into());
    }
    let program = executable(root).ok_or(
        "Git not found. Install Git from https://git-scm.com/downloads and restart Kitweft.",
    )?;
    let output = Command::new(program)
        .args(["--no-pager", "-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .output()
        .map_err(|error| format!("Could not start Git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(output.stdout)
}

fn run(root: &Path, args: &[&str]) -> Result<String, String> {
    run_bytes(root, args).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn status(root: &Path) -> Result<String, String> {
    run(
        root,
        &["status", "--short", "--branch", "--untracked-files=normal"],
    )
}

pub fn staged_diff(root: &Path) -> Result<String, String> {
    run(
        root,
        &["diff", "--cached", "--no-ext-diff", "--no-textconv"],
    )
}

pub fn diff(root: &Path) -> Result<String, String> {
    let staged = staged_diff(root)?;
    let unstaged = run(root, &["diff", "--no-ext-diff", "--no-textconv"])?;
    Ok(format!(
        "Staged changes\n{staged}\nUnstaged changes\n{unstaged}"
    ))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub path: PathBuf,
    pub staged: bool,
    pub unstaged: bool,
}

/// Read one status record per file. -z preserves spaces, newlines and pathspec punctuation.
pub fn changes(root: &Path) -> Result<Vec<Change>, String> {
    let output = run_bytes(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    parse_changes(&output)
}

/// Branch tracking uses the last locally fetched refs. Reading it never contacts the remote.
pub fn snapshot(root: &Path) -> Result<(String, Vec<Change>), String> {
    let output = run_bytes(
        root,
        &[
            "status",
            "--porcelain=v1",
            "--branch",
            "--ahead-behind",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    let mut records = output.splitn(2, |&b| b == 0);
    let header = records
        .next()
        .and_then(|v| v.strip_prefix(b"## "))
        .ok_or("Missing Git branch header")?;
    let changes = parse_changes(records.next().ok_or("Incomplete Git status")?)?;
    Ok((String::from_utf8_lossy(header).into_owned(), changes))
}

fn parse_changes(output: &[u8]) -> Result<Vec<Change>, String> {
    let mut result = Vec::new();
    for record in output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        if record.len() < 4 || record[2] != b' ' {
            return Err("Could not parse Git status".into());
        }
        let x = record[0];
        let y = record[1];
        if !matches!(
            x,
            b' ' | b'M' | b'A' | b'D' | b'?' | b'U' | b'T' | b'C' | b'R'
        ) || !matches!(
            y,
            b' ' | b'M' | b'A' | b'D' | b'?' | b'U' | b'T' | b'C' | b'R'
        ) {
            return Err("Unrecognized Git status".into());
        }
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(OsStr::from_bytes(&record[3..]))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(
            String::from_utf8(record[3..].to_vec())
                .map_err(|_| "Git returned a filename that is not UTF-8")?,
        );
        result.push(Change {
            path,
            staged: x != b' ' && x != b'?',
            unstaged: y != b' ' || x == b'?',
        });
    }
    Ok(result)
}

/// Stage or unstage the selected file after confirming it still has the selected status.
pub fn set_staged(root: &Path, change: &Change, stage: bool) -> Result<(), String> {
    let current = changes(root)?;
    if !current.contains(change) {
        return Err("Git status changed; refresh the file list".into());
    }
    if change.staged && change.unstaged
        || current
            .iter()
            .filter(|item| item.path == change.path)
            .count()
            != 1
    {
        return Err(
            "Mixed or conflicting changes. Review both versions before changing the index.".into(),
        );
    }
    let index_entry = || {
        run_bytes(
            root,
            &[
                OsStr::new("ls-files"),
                OsStr::new("--stage"),
                OsStr::new("-z"),
                OsStr::new("--"),
                change.path.as_os_str(),
            ],
        )
    };
    let before = index_entry()?;
    if stage {
        if change.staged {
            return Err("File already has staged changes; unstage or choose a patch".into());
        }
        run_bytes(
            root,
            &[OsStr::new("add"), OsStr::new("--"), change.path.as_os_str()],
        )?;
    } else {
        if !change.staged {
            return Err("File has no staged changes".into());
        }
        let staged_diff = run_bytes(
            root,
            &[
                OsStr::new("diff"),
                OsStr::new("--cached"),
                OsStr::new("--name-status"),
                OsStr::new("-z"),
                OsStr::new("--no-renames"),
                OsStr::new("--"),
                change.path.as_os_str(),
            ],
        )?;
        let added = staged_diff.starts_with(b"A\0");
        // Newly staged files have no HEAD version, including on an unborn branch.
        if added {
            run_bytes(
                root,
                &[
                    OsStr::new("rm"),
                    OsStr::new("--cached"),
                    OsStr::new("--"),
                    change.path.as_os_str(),
                ],
            )?;
        } else {
            run_bytes(
                root,
                &[
                    OsStr::new("restore"),
                    OsStr::new("--staged"),
                    OsStr::new("--"),
                    change.path.as_os_str(),
                ],
            )?;
        }
    }
    if index_entry()? == before {
        return Err("Index unchanged. Check nested repositories and file filters.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn detection_skips_workspace_programs_and_handles_missing_git() {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-git-detect-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let root = base.join("workspace");
        fs::create_dir(&root).unwrap();
        let name = format!("git{}", std::env::consts::EXE_SUFFIX);
        let search = std::env::join_paths([root.as_path(), base.as_path()]).unwrap();
        let find = || crate::environment::find_tool(&root, "git", &search);
        assert!(find().is_none());
        fs::copy(std::env::current_exe().unwrap(), root.join(&name)).unwrap();
        assert!(find().is_none());
        fs::rename(root.join(&name), base.join(&name)).unwrap();
        assert_eq!(find(), Some(base.join(&name)));
        fs::remove_dir_all(base).unwrap();
    }

    fn git(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=.git/no-hooks",
            ])
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn reports_changes_without_touching_the_index() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-git-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        fs::write(root.join("staged.txt"), "staged\n").unwrap();
        git(&root, &["add", "staged.txt"]);
        fs::write(root.join("unstaged.txt"), "base\n").unwrap();
        git(&root, &["add", "unstaged.txt"]);
        git(&root, &["commit", "-qm", "base"]);
        fs::write(root.join("staged.txt"), "new staged\n").unwrap();
        git(&root, &["add", "staged.txt"]);
        fs::write(root.join("unstaged.txt"), "changed worktree\n").unwrap();
        fs::write(root.join("new.txt"), "untracked\n").unwrap();
        let before = git(&root, &["diff", "--cached", "--binary"]);

        let state = status(&root).unwrap();
        let (branch, files) = snapshot(&root).unwrap();
        assert!(!branch.is_empty());
        assert_eq!(files, changes(&root).unwrap());
        assert_eq!(files.len(), 3);
        assert!(state.contains("## "));
        assert!(state.contains("M  staged.txt"));
        assert!(state.contains(" M unstaged.txt"));
        assert!(state.contains("?? new.txt"));
        let changes = diff(&root).unwrap();
        assert!(changes.contains("+new staged"));
        assert!(changes.contains("+changed worktree"));
        assert_eq!(before, git(&root, &["diff", "--cached", "--binary"]));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_unselected_directory() {
        assert!(status(Path::new("/")).is_err());
        assert!(diff(Path::new("/")).is_err());
        assert!(changes(Path::new("/")).is_err());
    }

    #[test]
    fn stages_literal_file_names_and_preserves_unborn_worktree() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-stage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        #[cfg(unix)]
        let names = ["-dash.txt", "a\nline.txt", ":(glob)*.txt"];
        #[cfg(not(unix))]
        let names = ["-dash.txt", "a line.txt", "[a].txt"];
        for name in names {
            fs::write(root.join(name), name).unwrap();
        }
        let first = changes(&root).unwrap();
        assert_eq!(first.len(), 3);
        for item in first {
            assert!(!item.staged && item.unstaged);
            set_staged(&root, &item, true).unwrap();
        }
        let staged = changes(&root).unwrap();
        assert_eq!(staged.len(), 3);
        for item in staged {
            assert!(item.staged && !item.unstaged);
            set_staged(&root, &item, false).unwrap();
            assert!(root.join(&item.path).exists());
        }
        assert_eq!(changes(&root).unwrap().len(), 3);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_mixed_and_stale_stage_without_mutating_index() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-mixed-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        fs::write(root.join("file.txt"), "base\n").unwrap();
        git(&root, &["add", "file.txt"]);
        git(&root, &["commit", "-qm", "base"]);
        fs::write(root.join("file.txt"), "first\n").unwrap();
        let unstaged = changes(&root).unwrap().remove(0);
        set_staged(&root, &unstaged, true).unwrap();
        assert!(changes(&root).unwrap().remove(0).staged);
        set_staged(&root, &changes(&root).unwrap().remove(0), false).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("file.txt")).unwrap(),
            "first\n"
        );
        git(&root, &["add", "file.txt"]);
        fs::write(root.join("file.txt"), "second\n").unwrap();
        let mixed = changes(&root).unwrap().remove(0);
        let before = git(&root, &["diff", "--cached", "--binary"]);
        assert!(set_staged(&root, &unstaged, true).is_err());
        assert!(set_staged(&root, &mixed, true).is_err());
        assert_eq!(git(&root, &["diff", "--cached", "--binary"]), before);
        assert!(set_staged(&root, &mixed, false).is_err());
        assert_eq!(git(&root, &["diff", "--cached", "--binary"]), before);
        assert_eq!(
            fs::read_to_string(root.join("file.txt")).unwrap(),
            "second\n"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preserves_new_file_with_index_only_content() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-added-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        fs::write(root.join("base.txt"), "base").unwrap();
        git(&root, &["add", "base.txt"]);
        git(&root, &["commit", "-qm", "base"]);
        fs::write(root.join("new.txt"), "first").unwrap();
        git(&root, &["add", "new.txt"]);
        fs::write(root.join("new.txt"), "second").unwrap();
        let mixed = changes(&root).unwrap().remove(0);
        assert!(mixed.staged && mixed.unstaged);
        assert!(set_staged(&root, &mixed, false).is_err());
        assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "second");
        assert_eq!(git(&root, &["show", ":new.txt"]), "first");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_noop_stage_of_dirty_submodule() {
        let root = std::env::temp_dir().join(format!("kitweft-submodule-{}", std::process::id()));
        let sub = root.join("sub");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&sub).unwrap();
        for repo in [&root, &sub] {
            git(repo, &["init", "-q"]);
            git(repo, &["config", "user.name", "Test"]);
            git(repo, &["config", "user.email", "test@example.invalid"]);
            git(repo, &["config", "commit.gpgsign", "false"]);
        }
        git(&sub, &["commit", "-qm", "base", "--allow-empty"]);
        git(&root, &["add", "sub"]);
        git(&root, &["commit", "-qm", "base"]);
        fs::write(sub.join("new.txt"), "abc").unwrap();
        let change = changes(&root).unwrap().remove(0);
        let result = set_staged(&root, &change, true);
        let diff = git(&root, &["diff", "--cached"]);
        fs::remove_dir_all(root).unwrap();
        assert_eq!(diff, "");
        assert!(
            result.is_err(),
            "Stage returned success without changing the index"
        );
    }
}
