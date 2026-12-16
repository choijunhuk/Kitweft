#[cfg(all(test, unix))]
mod live;
pub mod overlap;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub available: bool,
    pub bare: bool,
    pub dirty: bool,
    pub ignored: bool,
    pub locked: bool,
    pub merged: bool,
    pub owned: bool,
    pub pending_edit: Option<String>,
    pub overlapping_paths: Vec<PathBuf>,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(crate::native_tool_path(root))
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Could not start Git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    String::from_utf8(git(root, args)?).map_err(|_| "Git returned a non-UTF-8 response".into())
}

fn common(root: &Path) -> Result<PathBuf, String> {
    let path = text(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Path::new(path.trim())
        .canonicalize()
        .map_err(|e| e.to_string())
}

type WorktreeRecord = (PathBuf, Option<String>, String, bool, bool);

fn listed(root: &Path) -> Result<Vec<WorktreeRecord>, String> {
    let raw = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut result = Vec::new();
    for item in raw
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .split(|part| part.is_empty())
    {
        if item.is_empty() {
            continue;
        }
        let mut path = None;
        let mut branch = None;
        let mut head = None;
        let mut invalid = false;
        let mut locked = false;
        let mut bare = false;
        for line in item {
            let line = std::str::from_utf8(line).map_err(|_| "Worktree path is not UTF-8")?;
            if let Some(value) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(value));
            } else if let Some(value) = line.strip_prefix("branch refs/heads/") {
                branch = Some(value.to_owned());
            } else if let Some(value) = line.strip_prefix("HEAD ") {
                head = Some(value.to_owned());
            } else if line == "locked" || line.starts_with("locked ") {
                locked = true;
            } else if line == "bare" {
                bare = true;
            } else if line == "prunable" || line.starts_with("prunable ") {
                invalid = true;
            }
        }
        if invalid {
            continue;
        }
        let path = path.ok_or("Git omitted a worktree path")?;
        let path = path.canonicalize().unwrap_or_else(|_| {
            path.parent()
                .and_then(|parent| parent.canonicalize().ok())
                .and_then(|parent| path.file_name().map(|name| parent.join(name)))
                .unwrap_or(path)
        });
        let head = if bare {
            head.unwrap_or_default()
        } else {
            head.ok_or("Git omitted a worktree HEAD")?
        };
        result.push((path, branch, head, locked, bare));
    }
    Ok(result)
}

fn container(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let paths = listed(root)?;
    let main = paths
        .first()
        .ok_or("Git has no main worktree")?
        .0
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let parent = main.parent().ok_or("Main worktree has no parent")?;
    let name = main.file_name().ok_or("Main worktree has no name")?;
    Ok((parent.join(".kitweft-worktrees").join(name), common(root)?))
}

fn suffix(branch: &str) -> Result<String, String> {
    if branch.len() > 96 || branch.is_empty() || branch.chars().any(char::is_control) {
        return Err("Use a branch name of 1 to 96 bytes".into());
    }
    let key: String = branch
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    if key.len() + "branch-".len() + ".owned".len() > 255 {
        return Err("Branch name is too long for a Worktree path".into());
    }
    Ok(key)
}

fn owner(container: &Path, common: &Path) -> Result<bool, String> {
    let metadata = container.symlink_metadata().map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(false);
    }
    Ok(fs::read_to_string(container.join(".kitweft-owner"))
        .ok()
        .as_deref()
        == common.to_str())
}

fn changes(root: &Path, ignored: bool) -> Result<(BTreeSet<PathBuf>, bool, bool), String> {
    let mut args = vec![
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        "--untracked-files=all",
    ];
    if ignored {
        args.push("--ignored=matching");
    }
    let raw = git(root, &args)?;
    let mut paths = BTreeSet::new();
    let mut has_ignored = false;
    let mut dirty = false;
    for row in raw.split(|byte| *byte == 0).filter(|row| !row.is_empty()) {
        if row.len() < 4 || row[2] != b' ' {
            return Err("Invalid Git status".into());
        }
        if row.starts_with(b"!! ") {
            has_ignored = true;
        } else {
            dirty = true;
        }
        let name = std::str::from_utf8(&row[3..]).map_err(|_| "Non-UTF-8 changed path")?;
        paths.insert(PathBuf::from(name));
    }
    Ok((paths, has_ignored, dirty))
}

pub fn list(root: &Path) -> Result<Vec<Tree>, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let (container, common) = container(&root)?;
    let managed = owner(&container, &common).unwrap_or(false);
    let paths = listed(&root)?;
    let base = paths.first().and_then(|entry| {
        if entry.2.is_empty() {
            text(&entry.0, &["rev-parse", "HEAD"]).ok()
        } else {
            Some(entry.2.clone())
        }
    });
    let current = if text(&root, &["rev-parse", "--is-bare-repository"])
        .ok()
        .is_some_and(|v| v.trim() == "true")
    {
        BTreeSet::new()
    } else {
        changes(&root, false)?.0
    };
    paths
        .into_iter()
        .map(|(path, branch, head, locked, bare)| {
            let canonical = path.canonicalize().ok();
            let available = canonical.is_some() && !bare;
            let (changed, ignored, dirty) = if let Some(path) = canonical.as_ref().filter(|_| !bare)
            {
                changes(path, true)?
            } else {
                (BTreeSet::new(), false, false)
            };
            let merged = available
                && base.as_ref().is_some_and(|base| {
                    git(&root, &["merge-base", "--is-ancestor", &head, base.trim()]).is_ok()
                });
            let owned = available
                && managed
                && branch
                    .as_ref()
                    .and_then(|branch| suffix(branch).ok())
                    .is_some_and(|key| {
                        let expected = container.join(format!("branch-{key}"));
                        canonical.as_ref() == Some(&expected)
                            && fs::read_to_string(container.join(format!("branch-{key}.owned")))
                                .ok()
                                .as_deref()
                                == branch.as_deref()
                    });
            let overlapping_paths = if available && canonical.as_ref() != Some(&root) {
                current.intersection(&changed).cloned().collect()
            } else {
                Vec::new()
            };
            let pending_edit = if owned {
                let marker = container.join(format!(
                    "branch-{}.pending",
                    suffix(branch.as_deref().ok_or("Missing branch")?)?
                ));
                read_pending(&marker)?
            } else {
                None
            };
            Ok(Tree {
                pending_edit,
                path: canonical.unwrap_or(path),
                branch,
                head,
                available,
                bare,
                dirty,
                ignored,
                locked,
                merged,
                owned,
                overlapping_paths,
            })
        })
        .collect()
}

pub fn create(root: &Path, branch: &str) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    text(&root, &["check-ref-format", "--branch", branch])?;
    let key = suffix(branch)?;
    let (container, common) = container(&root)?;
    let parent = container.parent().ok_or("No worktree parent")?;
    if parent
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err("Worktree parent is a link".into());
    }
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if container.exists() {
        if !owner(&container, &common)? {
            return Err("Worktree container belongs to another repository".into());
        }
    } else {
        fs::create_dir(&container).map_err(|e| e.to_string())?;
        fs::write(
            container.join(".kitweft-owner"),
            common.to_str().ok_or("Non-UTF-8 repository path")?,
        )
        .map_err(|e| e.to_string())?;
    }
    let target = container.join(format!("branch-{key}"));
    let marker = container.join(format!("branch-{key}.owned"));
    if target.symlink_metadata().is_ok() || marker.symlink_metadata().is_ok() {
        return Err("Worktree path or marker already exists".into());
    }
    let git_target = crate::native_tool_path(&target);
    let target_str = git_target.to_str().ok_or("Non-UTF-8 target")?;
    git(&root, &["worktree", "add", "-b", branch, "--", target_str]).map_err(|e| {
        if target.exists() {
            format!(
                "{e} · Git left a worktree at {}. Inspect it before cleanup",
                target.display()
            )
        } else {
            e
        }
    })?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(branch.as_bytes())
        })
        .map_err(|e| {
            format!(
                "Worktree created but ownership marker failed: {e}. Inspect {} before cleanup",
                target.display()
            )
        })?;
    target.canonicalize().map_err(|e| e.to_string())
}

/// A one-task assignment. It is not part of a saved role profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditTarget {
    root: PathBuf,
    base: String,
    path: PathBuf,
    branch: String,
    head: String,
}
impl EditTarget {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn branch(&self) -> &str {
        &self.branch
    }
    pub fn head(&self) -> &str {
        &self.head
    }
    pub(crate) fn project(&self) -> &Path {
        &self.root
    }
    pub fn base(&self) -> &str {
        &self.base
    }
    pub(crate) fn review(root: &Path, target: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if !root.join(".git").is_dir()
            || !target.is_absolute()
            || target == root
            || target.is_symlink()
        {
            return Err("Choose a managed linked worktree from the main checkout".into());
        }
        let tree = list(&root)?
            .into_iter()
            .find(|t| {
                t.path == target
                    && t.available
                    && t.owned
                    && t.pending_edit.is_none()
                    && !t.locked
                    && !t.bare
                    && !t.dirty
                    && !t.ignored
            })
            .ok_or("Choose a clean managed worktree without ignored files")?;
        let branch = tree.branch.ok_or("A named worktree branch is required")?;
        let base = text(&root, &["rev-parse", "HEAD"])?.trim().to_owned();
        let edit = Self {
            root,
            base,
            path: tree.path,
            branch,
            head: tree.head,
        };
        edit.identity()?;
        Ok(edit)
    }
    pub(crate) fn changed_paths(&self) -> Result<Vec<PathBuf>, String> {
        self.identity()?;
        Ok(changes(&self.path, false)?.0.into_iter().collect())
    }
    fn identity(&self) -> Result<(), String> {
        let (dir, git_dir) = container(&self.root)?;
        let marker = dir.join(format!("branch-{}.owned", suffix(&self.branch)?));
        if !owner(&dir, &git_dir)?
            || marker.is_symlink()
            || fs::read_to_string(marker).as_deref().ok() != Some(self.branch.as_str())
            || git_dir.starts_with(&self.path)
            || self.root.starts_with(&self.path)
            || self.path.starts_with(&self.root)
            || self.path.join(".git").is_symlink()
            || !self.path.join(".git").is_file()
            || text(&self.path, &["symbolic-ref", "--short", "HEAD"])?.trim() != self.branch
            || self.path.canonicalize().map_err(|e| e.to_string())? != self.path
            || git_dir != common(&self.path)?
            || text(&self.root, &["rev-parse", "HEAD"])?.trim() != self.base
            || !listed(&self.root)?
                .iter()
                .any(|(path, branch, head, locked, bare)| {
                    path == &self.path
                        && branch.as_ref() == Some(&self.branch)
                        && head == &self.head
                        && !locked
                        && !bare
                })
        {
            return Err("Worktree or reviewed Git revision changed".into());
        }
        Ok(())
    }
    pub(crate) fn check(&self, clean: bool) -> std::io::Result<()> {
        use crate::policy::{self, Action, Actor};
        self.identity().map_err(std::io::Error::other)?;
        if clean {
            crate::git::require_visible_index(&self.path).map_err(std::io::Error::other)?;
            let (_, ignored, dirty) = changes(&self.path, true).map_err(std::io::Error::other)?;
            if dirty || ignored {
                return Err(std::io::Error::other("Review the changed worktree again"));
            }
        }
        for path in [&self.root, &self.path] {
            for action in [Action::Agent, Action::Transfer] {
                policy::check_for(path, Actor::Role, action)?;
                policy::check_for(path, Actor::User, action)?;
            }
            policy::check(path, Action::AgentWrite)?;
            policy::check_for(path, Actor::Role, Action::DelegatedEdit)?;
        }
        Ok(())
    }
    pub(crate) fn acquire(&self) -> std::io::Result<EditLease> {
        let lock = lock_branch(&self.root, &self.branch).map_err(std::io::Error::other)?;
        if Self::review(&self.root, &self.path).map_err(std::io::Error::other)? != *self {
            return Err(std::io::Error::other("Assignment changed. Review again."));
        }
        self.check(true)?;
        Ok(EditLease {
            target: self.clone(),
            pending: None,
            _lock: lock,
        })
    }
}

pub(crate) struct EditLease {
    pub(crate) target: EditTarget,
    pending: Option<(PathBuf, String)>,
    _lock: fs::File,
}

fn read_pending(path: &Path) -> Result<Option<String>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && meta.len() == 32 => {}
        _ => return Err("Invalid pending edit marker".into()),
    }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid pending edit identity".into());
    }
    Ok(Some(text))
}
impl EditLease {
    pub(crate) fn mark_sent(&mut self) -> std::io::Result<()> {
        use std::io::{Error, Write};
        let (dir, _) = container(&self.target.root).map_err(Error::other)?;
        let path = dir.join(format!(
            "branch-{}.pending",
            suffix(&self.target.branch).map_err(Error::other)?
        ));
        let id = format!(
            "{:032x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(Error::other)?
                .as_nanos()
        );
        let mut file = fs::File::create_new(&path)?;
        file.write_all(id.as_bytes())?;
        file.sync_all()?;
        self.pending = Some((path, id));
        Ok(())
    }
    pub(crate) fn finish(&mut self) -> Result<(), String> {
        let (path, id) = self.pending.as_ref().ok_or("No active edit")?;
        if read_pending(path)?.as_ref() != Some(id) {
            return Err("Edit marker changed".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())?;
        self.pending = None;
        Ok(())
    }
}

/// Acknowledge a reviewed interrupted task without sending any request or changing Git.
pub fn acknowledge_edit(root: &Path, expected: &Tree) -> Result<(), String> {
    let branch = expected.branch.as_deref().ok_or("Missing branch")?;
    let _lock = lock_branch(root, branch)?;
    let current = list(root)?
        .into_iter()
        .find(|tree| tree.path == expected.path)
        .ok_or("Worktree no longer listed")?;
    if !current.owned || current.pending_edit.is_none() || &current != expected {
        return Err("Worktree or pending edit changed. Review again.".into());
    }
    let (dir, _) = container(root)?;
    let path = dir.join(format!("branch-{}.pending", suffix(branch)?));
    if read_pending(&path)? != current.pending_edit {
        return Err("Edit changed after review".into());
    }
    fs::remove_file(path).map_err(|e| e.to_string())
}

fn lock_branch(root: &Path, branch: &str) -> Result<fs::File, String> {
    let (dir, repo) = container(root)?;
    if !owner(&dir, &repo)? {
        return Err("Worktree owner changed".into());
    }
    let file = dir.join(format!("branch-{}.lease", suffix(branch)?));
    if file.is_symlink() {
        return Err("Invalid worktree lock".into());
    }
    let handle = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(file)
        .map_err(|e| e.to_string())?;
    handle
        .try_lock()
        .map_err(|_| "Worktree in use by another task".to_owned())?;
    Ok(handle)
}

pub fn remove(root: &Path, target: &Path) -> Result<(), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let target = target.canonicalize().map_err(|e| e.to_string())?;
    if target == root {
        return Err("Cannot remove the current worktree".into());
    }
    let tree = list(&root)?
        .into_iter()
        .find(|tree| tree.path == target)
        .ok_or("Worktree is no longer listed")?;
    if !tree.owned || tree.dirty || tree.ignored || tree.locked || !tree.merged {
        return Err("Worktree is not owned, clean and merged".into());
    }
    let branch = tree
        .branch
        .ok_or("Detached worktree is not removable here")?;
    let _lease = lock_branch(&root, &branch)?;
    let (dir, _) = container(&root)?;
    if read_pending(&dir.join(format!("branch-{}.pending", suffix(&branch)?)))?.is_some() {
        return Err("Inspect the unconfirmed editing task before removal".into());
    }
    crate::git::require_visible_index(&target)?;
    let (_, ignored, dirty) = changes(&target, true)?;
    if ignored || dirty || text(&target, &["rev-parse", "HEAD"])?.trim() != tree.head {
        return Err("Worktree changed during removal review".into());
    }
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        let location = text(&target, &["rev-parse", "--git-path", name])?;
        let location = Path::new(location.trim());
        let location = if location.is_absolute() {
            location.to_path_buf()
        } else {
            target.join(location)
        };
        if location.exists() {
            return Err("Finish the Git operation before removal".into());
        }
    }
    let (container, _) = container(&root)?;
    let marker = container.join(format!("branch-{}.owned", suffix(&branch)?));
    let git_target = crate::native_tool_path(&target);
    git(
        &root,
        &[
            "worktree",
            "remove",
            "--",
            git_target.to_str().ok_or("Non-UTF-8 target")?,
        ],
    )?;
    fs::remove_file(marker)
        .map_err(|e| format!("Worktree removed but marker cleanup failed: {e}"))?;
    Ok(())
}

/// A reviewed foreground service configuration. It does not sandbox filesystem or network access.
#[derive(Clone, Debug)]
pub enum IsolationProfile {
    Process,
    Sqlite,
    Compose { file: PathBuf },
}

#[derive(Clone, Debug)]
pub struct ComposeDetails {
    pub file: PathBuf,
    pub project: String,
    config_digest: String,
    version: (u64, std::time::SystemTime),
}
impl ComposeDetails {
    fn recheck(
        &self,
        exe: &Path,
        tree: &Path,
        data: &Path,
        cache: &Path,
        temp: &Path,
    ) -> Result<(), String> {
        let meta = exe.symlink_metadata().map_err(|e| e.to_string())?;
        if !meta.is_file()
            || (meta.len(), meta.modified().map_err(|e| e.to_string())?) != self.version
            || !self.file.starts_with(tree)
            || !self.file.is_file()
            || [&self.file, exe, tree, data, cache, temp]
                .iter()
                .any(|p| p.canonicalize().as_deref().ok() != Some(*p))
        {
            return Err(
                "Compose executable or paths changed. Restore the reviewed files and retry.".into(),
            );
        }
        let config = compose_config(exe, &self.file, &self.project, tree, data, cache, temp)?;
        validate_compose(&config, &self.project)?;
        if digest(&config) != self.config_digest {
            return Err(
                "Compose settings changed. Restore the reviewed configuration and retry.".into(),
            );
        }
        Ok(())
    }
}

pub struct ServicePlan {
    root: PathBuf,
    head: String,
    version: (u64, std::time::SystemTime),
    pub tree: PathBuf,
    pub executable: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub temp: PathBuf,
    pub port: u16,
    pub sqlite: Option<PathBuf>,
    pub compose: Option<ComposeDetails>,
    reservation: Option<crate::monitor::Reservation>,
}
pub struct Service {
    lease: Option<fs::File>,
    child: std::process::Child,
    pub tree: PathBuf,
    pub port: u16,
    stopped: bool,
    compose: Option<(PathBuf, ComposeDetails, PathBuf, PathBuf, PathBuf)>,
}
impl Service {
    pub fn compose_project(&self) -> Option<&str> {
        self.compose
            .as_ref()
            .map(|(_, details, _, _, _)| details.project.as_str())
    }
    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.stopped = true;
            if self.compose.is_none() {
                self.lease = None;
            }
        }
        Ok(status)
    }
    pub fn stop(&mut self) -> std::io::Result<()> {
        if !self.stopped && self.try_wait()?.is_none() {
            #[cfg(unix)]
            {
                // The group was created for this unreaped child and cannot be reused yet.
                let result = unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
                if result != 0
                    && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            #[cfg(not(unix))]
            if self.child.try_wait()?.is_none() {
                self.child.kill()?;
            }
            self.child.wait()?;
            self.stopped = true;
        }
        if let Some((executable, details, data, cache, temp)) = &self.compose {
            details
                .recheck(executable, &self.tree, data, cache, temp)
                .map_err(std::io::Error::other)?;
            let mut command = Command::new(executable);
            compose_args(&mut command, &details.project, &details.file)
                .arg("down")
                .args(["--timeout", "5"])
                .current_dir(&self.tree)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            service_environment(&mut command, data, cache, temp, 0, None);
            let mut child = command.spawn()?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(35);
            loop {
                if let Some(status) = child.try_wait()? {
                    if !status.success() {
                        return Err(std::io::Error::other("Compose down failed"));
                    }
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    kill_owned(&mut child);
                    return Err(std::io::Error::other("Compose down timed out"));
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            self.compose = None;
        }
        self.lease = None;
        Ok(())
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn digest(data: &[u8]) -> String {
    let hash = data.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}
fn kill_owned(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}
fn validate_sqlite_path(path: &Path) -> Result<(), String> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() > 1 {
                    return Err("SQLite file has multiple hard links".into());
                }
            }
            Ok(())
        }
        Ok(_) => Err("SQLite path must be a regular file, not a link".into()),
    }
}

fn service_environment(
    command: &mut Command,
    data: &Path,
    cache: &Path,
    temp: &Path,
    port: u16,
    sqlite: Option<&Path>,
) {
    command
        .env_clear()
        .env("HOME", data)
        .env("XDG_DATA_HOME", data)
        .env("XDG_CACHE_HOME", cache)
        .env("TMPDIR", temp)
        .env("TMP", temp)
        .env("TEMP", temp);
    if port != 0 {
        command.env("KITWEFT_PORT", port.to_string());
    } else {
        // Only Compose has no reserved host port. Never use an ambient Docker context.
        command.env(
            "DOCKER_HOST",
            if cfg!(windows) {
                "npipe:////./pipe/docker_engine"
            } else {
                "unix:///var/run/docker.sock"
            },
        );
    }
    if let Some(path) = sqlite {
        command.env("KITWEFT_SQLITE_PATH", path);
    }
}

fn compose_args<'a>(command: &'a mut Command, project: &str, file: &Path) -> &'a mut Command {
    let name = Path::new(command.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name != "docker-compose"
        && !name.strip_prefix("docker-compose-").is_some_and(|v| {
            v.trim_start_matches('v')
                .starts_with(|c: char| c.is_ascii_digit())
        })
    {
        command.arg("compose");
    }
    command
        .arg("--project-name")
        .arg(project)
        .arg("--file")
        .arg(file)
}

fn compose_config(
    executable: &Path,
    file: &Path,
    project: &str,
    working_dir: &Path,
    data: &Path,
    cache: &Path,
    temp: &Path,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let mut command = Command::new(executable);
    compose_args(&mut command, project, file)
        .args(["config", "--format", "json"])
        .current_dir(working_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    service_environment(&mut command, data, cache, temp, 0, None);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not inspect Compose configuration: {e}"))?;
    let stdout = child.stdout.take().ok_or("Compose output unavailable")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(512 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                kill_owned(&mut child);
                return Err("Compose inspection timed out".into());
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| "Compose output reader failed")?
        .map_err(|e| e.to_string())?;
    if !status.success() || bytes.len() > 512 * 1024 {
        return Err("Compose configuration failed or exceeded 512 KiB".into());
    }
    Ok(bytes)
}

fn validate_compose(bytes: &[u8], project: &str) -> Result<(), String> {
    let config: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid Compose JSON: {e}"))?;
    let services = config["services"]
        .as_object()
        .filter(|services| !services.is_empty())
        .ok_or("Compose configuration has no services")?;
    for (name, service) in services {
        if !service.is_object() {
            return Err(format!("Compose service {name} is not an object"));
        }
        for key in [
            "ports",
            "volumes",
            "devices",
            "cap_add",
            "security_opt",
            "secrets",
            "configs",
            "build",
            "extends",
            "volumes_from",
            "extra_hosts",
            "container_name",
            "network_mode",
            "pid",
            "ipc",
            "uts",
            "cgroupns_mode",
            "cgroup",
            "cgroup_parent",
            "userns_mode",
        ] {
            let value = &service[key];
            if !value.is_null()
                && !value.as_array().is_some_and(Vec::is_empty)
                && !value.as_object().is_some_and(serde_json::Map::is_empty)
                && value.as_str() != Some("")
                && value.as_bool() != Some(false)
            {
                return Err(format!(
                    "Compose service {name} uses unsupported {key}; host ports, mounts and host-level settings are not isolated"
                ));
            }
        }
        if service["privileged"] == true {
            return Err(format!("Compose service {name} requests privileged access"));
        }
    }
    for key in ["volumes", "networks"] {
        if let Some(entries) = config[key].as_object() {
            for (name, entry) in entries {
                if entry["external"] == true
                    || entry["name"].as_str().is_some_and(|value| {
                        !value.is_empty() && !value.starts_with(&format!("{project}_"))
                    })
                {
                    return Err(format!(
                        "Compose {key} {name} uses an external or fixed name"
                    ));
                }
            }
        }
    }
    Ok(())
}

pub fn prepare_service(
    root: &Path,
    target: &Path,
    executable: &Path,
    settings: &Path,
) -> Result<ServicePlan, String> {
    prepare_service_with_profile(
        root,
        target,
        executable,
        settings,
        IsolationProfile::Process,
    )
}

pub fn prepare_service_with_profile(
    root: &Path,
    target: &Path,
    executable: &Path,
    settings: &Path,
    profile: IsolationProfile,
) -> Result<ServicePlan, String> {
    let tree = list(root)?
        .into_iter()
        .find(|row| row.path == target && row.owned && row.available && !row.bare)
        .ok_or("Select an available managed worktree")?;
    let binary = executable.canonicalize().map_err(|e| e.to_string())?;
    if !binary.is_file() || !executable.is_absolute() {
        return Err("Choose an absolute executable file".into());
    }
    let mut hash = 0xcbf29ce484222325u64;
    for byte in tree.path.as_os_str().to_string_lossy().bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    let isolation_root = settings.join("isolation");
    let base = isolation_root.join(format!("{hash:016x}"));
    if !settings.is_absolute()
        || [settings, isolation_root.as_path(), &base]
            .iter()
            .any(|path| {
                path.symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
            })
    {
        return Err("Isolation settings path is a symlink".into());
    }
    for name in ["data", "cache", "temp"] {
        let path = base.join(name);
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err("Isolation directory is a symlink".into());
        }
        fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err("Isolation directory changed".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
    }
    let base = base.canonicalize().map_err(|e| e.to_string())?;
    let meta = binary.metadata().map_err(|e| e.to_string())?;
    let sqlite =
        matches!(&profile, IsolationProfile::Sqlite).then(|| base.join("data/app.sqlite3"));
    if let Some(path) = &sqlite {
        validate_sqlite_path(path)?;
    }
    let compose = match profile {
        IsolationProfile::Compose { file } => {
            if file
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err("Compose file cannot be a symlink".into());
            }
            let file = file.canonicalize().map_err(|e| e.to_string())?;
            if !file.starts_with(&tree.path)
                || !file.is_file()
                || file
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
                || file.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024
            {
                return Err(
                    "Choose a regular Compose file inside the selected worktree, up to 64 KiB"
                        .into(),
                );
            }
            let project = format!("kitweft-{hash:016x}");
            let config = compose_config(
                &binary,
                &file,
                &project,
                &tree.path,
                &base.join("data"),
                &base.join("cache"),
                &base.join("temp"),
            )?;
            validate_compose(&config, &project)?;
            Some(ComposeDetails {
                version: (meta.len(), meta.modified().map_err(|e| e.to_string())?),
                file,
                project,
                config_digest: digest(&config),
            })
        }
        _ => None,
    };
    let reservation = if compose.is_some() {
        None
    } else {
        Some(crate::monitor::reserve(0).map_err(|e| e.to_string())?)
    };
    let port = reservation
        .as_ref()
        .map_or(0, crate::monitor::Reservation::port);
    Ok(ServicePlan {
        root: root.to_owned(),
        head: tree.head,
        version: (meta.len(), meta.modified().map_err(|e| e.to_string())?),
        tree: tree.path,
        executable: binary,
        data: base.join("data"),
        cache: base.join("cache"),
        temp: base.join("temp"),
        port,
        sqlite,
        compose,
        reservation,
    })
}
impl ServicePlan {
    pub fn launch(self) -> Result<Service, String> {
        for dir in [&self.root, &self.tree] {
            crate::policy::check(dir, crate::policy::Action::Shell).map_err(|e| e.to_string())?;
        }
        let branch = text(&self.tree, &["symbolic-ref", "--short", "HEAD"])?;
        let lease = lock_branch(&self.root, branch.trim())?;
        let current = list(&self.root)?.into_iter().any(|row| {
            row.pending_edit.is_none()
                && row.branch.as_deref() == Some(branch.trim())
                && row.path == self.tree
                && row.owned
                && row.available
                && row.head == self.head
                && !row.bare
        });
        let meta = self
            .executable
            .symlink_metadata()
            .map_err(|e| e.to_string())?;
        if !current
            || !meta.is_file()
            || (meta.len(), meta.modified().map_err(|e| e.to_string())?) != self.version
            || [&self.data, &self.cache, &self.temp].iter().any(|dir| {
                !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                    || dir.canonicalize().ok().as_ref() != Some(*dir)
            })
        {
            return Err("Worktree, executable or service folders changed. Preview again.".into());
        }
        if let Some(path) = &self.sqlite {
            validate_sqlite_path(path)?;
        }
        if let Some(compose) = &self.compose {
            compose.recheck(
                &self.executable,
                &self.tree,
                &self.data,
                &self.cache,
                &self.temp,
            )?;
        }
        let mut command = Command::new(&self.executable);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        if let Some(compose) = &self.compose {
            compose_args(&mut command, &compose.project, &compose.file).arg("up");
        }
        service_environment(
            &mut command,
            &self.data,
            &self.cache,
            &self.temp,
            self.port,
            self.sqlite.as_deref(),
        );
        command
            .current_dir(&self.tree)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(reservation) = self.reservation {
            reservation.release();
        }
        let child = command.spawn().map_err(|e| e.to_string())?;
        Ok(Service {
            lease: Some(lease),
            child,
            port: self.port,
            tree: self.tree,
            stopped: false,
            compose: self
                .compose
                .map(|details| (self.executable, details, self.data, self.cache, self.temp)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    #[test]
    fn compose_invocation_supports_the_plugin_and_standalone_binary() {
        for (name, plugin) in [
            ("docker", true),
            ("docker-compose", false),
            ("docker-compose.exe", false),
            ("docker-compose-v2.29.7", false),
        ] {
            let mut command = Command::new(name);
            compose_args(
                &mut command,
                "kitweft-test",
                Path::new("work tree/compose.yaml"),
            )
            .arg("up");
            let mut args = command.get_args();
            if plugin {
                assert_eq!(args.next().unwrap(), "compose");
            }
            assert_eq!(
                args.collect::<Vec<_>>(),
                [
                    "--project-name",
                    "kitweft-test",
                    "--file",
                    "work tree/compose.yaml",
                    "up"
                ]
            );
        }
    }

    pub(super) fn command(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(crate::native_tool_path(root))
            .args(args)
            .stdout(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn compose_profile_rejects_host_resources_and_accepts_namespaced_network() {
        let project = "kitweft-test";
        let safe = serde_json::json!({"services":{"db":{"image":"sqlite-mock","expose":["5432"]}},"networks":{"default":{"name":"kitweft-test_default"}}});
        assert!(validate_compose(safe.to_string().as_bytes(), project).is_ok());
        for service in [
            serde_json::json!({"ports":[{"published":"5432","target":5432}]}),
            serde_json::json!({"volumes":[{"type":"bind","source":"/tmp/shared","target":"/data"}]}),
            serde_json::json!({"network_mode":"host"}),
            serde_json::json!({"cgroup":"host"}),
            serde_json::json!({"privileged":true}),
            serde_json::json!({"build":{"context":"."}}),
        ] {
            let config = serde_json::json!({"services":{"db":service}});
            assert!(
                validate_compose(config.to_string().as_bytes(), project).is_err(),
                "{config}"
            );
        }
        let external = serde_json::json!({"services":{"db":{"image":"mock"}},"networks":{"shared":{"external":true}}});
        assert!(validate_compose(external.to_string().as_bytes(), project).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn compose_inspection_uses_launch_environment_for_interpolation() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("kitweft-compose-env-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let script = root.join("compose-mock");
        fs::write(&script, "#!/bin/sh\nif [ -n \"$TMP\" ]; then printf '%s' '{\"services\":{\"db\":{\"network_mode\":\"host\"}}}'; else printf '%s' '{\"services\":{\"db\":{\"image\":\"mock\"}}}'; fi\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let file = root.join("compose.yaml");
        fs::write(&file, "services: {}\n").unwrap();
        let data = root.join("data");
        let cache = root.join("cache");
        let temp = root.join("temp");
        for dir in [&data, &cache, &temp] {
            fs::create_dir_all(dir).unwrap();
        }
        let output =
            compose_config(&script, &file, "kitweft-test", &root, &data, &cache, &temp).unwrap();
        assert!(validate_compose(&output, "kitweft-test").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn protects_user_data_and_only_removes_owned_merged_tree() {
        let scope = std::env::temp_dir().join(format!("kitweft-worktrees-{}", std::process::id()));
        let main = scope.join("main");
        fs::create_dir_all(&main).unwrap();
        let main = main.canonicalize().unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("file.txt"), "base").unwrap();
        command(&main, &["add", "file.txt"]);
        command(&main, &["commit", "-qm", "base"]);
        let branch = "feature/safe";
        let too_long = "가".repeat(27);
        assert!(create(&main, &too_long).is_err());
        assert_eq!(listed(&main).unwrap().len(), 1);
        let path = create(&main, branch).unwrap();
        assert!(EditTarget::review(&main, &main).is_err());
        let target = EditTarget::review(&main, &path).unwrap();
        command(&path, &["update-index", "--skip-worktree", "file.txt"]);
        fs::write(path.join("file.txt"), "hidden").unwrap();
        assert!(target.acquire().is_err());
        assert!(remove(&main, &path).is_err());
        assert_eq!(fs::read_to_string(path.join("file.txt")).unwrap(), "hidden");
        command(&path, &["update-index", "--no-skip-worktree", "file.txt"]);
        fs::write(path.join("file.txt"), "base").unwrap();
        let lease = target.acquire().unwrap();
        assert!(target.acquire().is_err());
        assert!(remove(&main, &path).is_err());
        assert!(path.is_dir());
        drop(lease);
        let mut active = target.acquire().unwrap();
        active.mark_sent().unwrap();
        let pending = list(&main)
            .unwrap()
            .into_iter()
            .find(|t| t.path == path)
            .unwrap();
        assert!(pending.pending_edit.is_some());
        assert!(acknowledge_edit(&main, &pending).is_err());
        drop(active);
        assert!(remove(&main, &path).is_err());
        assert!(target.acquire().is_err());
        acknowledge_edit(&main, &pending).unwrap();
        let mut second = target.acquire().unwrap();
        second.mark_sent().unwrap();
        drop(second);
        assert!(acknowledge_edit(&main, &pending).is_err());
        let current = list(&main)
            .unwrap()
            .into_iter()
            .find(|t| t.path == path)
            .unwrap();
        acknowledge_edit(&main, &current).unwrap();
        let mut completed = target.acquire().unwrap();
        completed.mark_sent().unwrap();
        completed.finish().unwrap();
        drop(completed);
        fs::write(path.join("untracked"), "keep").unwrap();
        assert_eq!(
            target.changed_paths().unwrap(),
            vec![PathBuf::from("untracked")]
        );
        assert!(target.acquire().is_err());
        fs::remove_file(path.join("untracked")).unwrap();
        assert!(target.acquire().is_ok());
        #[cfg(unix)]
        {
            let first = prepare_service(
                &main,
                &path,
                Path::new("/usr/bin/true"),
                &scope.join("settings"),
            )
            .unwrap();
            let second = prepare_service(
                &main,
                &path,
                Path::new("/usr/bin/true"),
                &scope.join("settings"),
            )
            .unwrap();
            assert_ne!(first.port, second.port);
            assert!(first.data.is_dir() && first.cache.is_dir() && first.temp.is_dir());
            assert!(
                first
                    .data
                    .starts_with(scope.join("settings/isolation").canonicalize().unwrap())
            );
            let mock = scope.join("isolation-mock");
            fs::write(&mock, "#!/bin/sh\nif [ \"$6\" = config ]; then printf '%s' '{\"services\":{\"db\":{\"image\":\"mock\"}}}'; elif [ \"$6\" = down ]; then printf '%s %s %s' \"$6\" \"$7\" \"$8\" > \"$HOME/down-args\"; else printf '%s' \"$KITWEFT_SQLITE_PATH\" > \"$HOME/probe\"; fi\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&mock, fs::Permissions::from_mode(0o755)).unwrap();
            let sqlite = prepare_service_with_profile(
                &main,
                &path,
                &mock,
                &scope.join("settings"),
                IsolationProfile::Sqlite,
            )
            .unwrap();
            let expected_db = sqlite.data.join("app.sqlite3");
            assert_eq!(sqlite.sqlite.as_ref(), Some(&expected_db));
            let probe = sqlite.data.join("probe");
            let mut local = sqlite.launch().unwrap();
            assert!(target.acquire().is_err());
            assert!(remove(&main, &path).is_err());
            while local.try_wait().unwrap().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(
                fs::read_to_string(probe).unwrap(),
                expected_db.display().to_string()
            );
            local.stop().unwrap();
            let outside_db = scope.join("outside-db");
            fs::write(&outside_db, "protected").unwrap();
            std::os::unix::fs::symlink(&outside_db, &expected_db).unwrap();
            assert!(
                prepare_service_with_profile(
                    &main,
                    &path,
                    &mock,
                    &scope.join("settings"),
                    IsolationProfile::Sqlite
                )
                .is_err()
            );
            fs::remove_file(&expected_db).unwrap();
            fs::hard_link(&outside_db, &expected_db).unwrap();
            assert!(
                prepare_service_with_profile(
                    &main,
                    &path,
                    &mock,
                    &scope.join("settings"),
                    IsolationProfile::Sqlite
                )
                .is_err()
            );
            fs::remove_file(&expected_db).unwrap();
            let compose_file = path.join("compose.yaml");
            fs::write(&compose_file, "services:\n  db:\n    image: mock\n").unwrap();
            let compose = prepare_service_with_profile(
                &main,
                &path,
                &mock,
                &scope.join("settings"),
                IsolationProfile::Compose {
                    file: compose_file.clone(),
                },
            )
            .unwrap();
            assert_eq!(compose.port, 0);
            assert!(
                compose
                    .compose
                    .as_ref()
                    .unwrap()
                    .project
                    .starts_with("kitweft-")
            );
            let compose_data = compose.data.clone();
            let mut composed = compose.launch().unwrap();
            assert!(composed.compose_project().is_some());
            let moved = path.join("moved.yaml");
            fs::rename(&compose_file, &moved).unwrap();
            assert!(composed.stop().is_err());
            assert!(!compose_data.join("down-args").exists());
            fs::rename(moved, &compose_file).unwrap();
            composed.stop().unwrap();
            assert!(composed.compose_project().is_none());
            assert_eq!(
                fs::read_to_string(compose_data.join("down-args")).unwrap(),
                "down --timeout 5"
            );
            fs::remove_file(compose_file).unwrap();
            let mut finished = second.launch().unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while finished.try_wait().unwrap().is_none() {
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(finished.stopped);
            finished.stop().unwrap();
            let mut service = first.launch().unwrap();
            assert_eq!(service.tree, path);
            service.stop().unwrap();
        }
        let row = list(&main)
            .unwrap()
            .into_iter()
            .find(|row| row.path == path)
            .unwrap();
        assert!(row.owned && row.merged && !row.dirty);
        assert!(remove(&main, &main).is_err());
        fs::write(main.join("file.txt"), "main draft").unwrap();
        fs::write(path.join("file.txt"), "topic draft").unwrap();
        let row = list(&main)
            .unwrap()
            .into_iter()
            .find(|row| row.path == path)
            .unwrap();
        assert_eq!(row.overlapping_paths, vec![PathBuf::from("file.txt")]);
        assert!(remove(&main, &path).is_err());
        command(&main, &["restore", "file.txt"]);
        command(&path, &["restore", "file.txt"]);
        command(
            &main,
            &[
                "worktree",
                "lock",
                crate::native_tool_path(&path).to_str().unwrap(),
            ],
        );
        assert!(
            list(&main)
                .unwrap()
                .into_iter()
                .find(|row| row.path == path)
                .unwrap()
                .locked
        );
        assert!(remove(&main, &path).is_err());
        let away = path.with_extension("temporarily-missing");
        fs::rename(&path, &away).unwrap();
        let missing = list(&main)
            .unwrap()
            .into_iter()
            .find(|row| row.path == path)
            .unwrap();
        assert!(missing.locked && !missing.available);
        fs::rename(&away, &path).unwrap();
        command(
            &main,
            &[
                "worktree",
                "unlock",
                crate::native_tool_path(&path).to_str().unwrap(),
            ],
        );
        fs::write(path.join("draft.txt"), "user data").unwrap();
        assert!(remove(&main, &path).is_err());
        assert_eq!(
            fs::read_to_string(path.join("draft.txt")).unwrap(),
            "user data"
        );
        fs::remove_file(path.join("draft.txt")).unwrap();
        fs::write(path.join(".gitignore"), "cache/\n").unwrap();
        command(&path, &["add", ".gitignore"]);
        command(&path, &["commit", "-qm", "ignore"]);
        assert!(
            !list(&path)
                .unwrap()
                .into_iter()
                .find(|row| row.path == path)
                .unwrap()
                .merged
        );
        fs::create_dir(path.join("cache")).unwrap();
        fs::write(path.join("cache/item"), "important").unwrap();
        assert!(remove(&main, &path).is_err());
        command(&main, &["merge", "--ff-only", branch]);
        let row = list(&main)
            .unwrap()
            .into_iter()
            .find(|row| row.path == path)
            .unwrap();
        assert!(row.merged && row.ignored && !row.dirty);
        assert!(list(&main).unwrap()[0].overlapping_paths.is_empty());
        assert!(remove(&main, &path).is_err());
        assert_eq!(
            fs::read_to_string(path.join("cache/item")).unwrap(),
            "important"
        );
        fs::remove_dir_all(path.join("cache")).unwrap();
        assert!(remove(&main, &path).is_ok());
        assert!(!path.exists());
        fs::remove_dir_all(scope).unwrap();
    }

    #[test]
    fn bare_repository_is_visible_without_worktree_status() {
        let scope =
            std::env::temp_dir().join(format!("kitweft-worktrees-bare-{}", std::process::id()));
        let main = scope.join("main");
        let bare = scope.join("bare.git");
        let linked = scope.join("linked");
        fs::create_dir_all(&main).unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("a"), "base").unwrap();
        command(&main, &["add", "a"]);
        command(&main, &["commit", "-qm", "base"]);
        command(
            &main,
            &[
                "clone",
                "-q",
                "--bare",
                crate::native_tool_path(&main).to_str().unwrap(),
                crate::native_tool_path(&bare).to_str().unwrap(),
            ],
        );
        command(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                crate::native_tool_path(&linked).to_str().unwrap(),
            ],
        );
        let rows = list(&linked).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].bare && !rows[0].available);
        assert!(rows[1].available && rows[1].merged);
        fs::remove_dir_all(scope).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn failed_checkout_hook_reports_leftover_without_claiming_ownership() {
        use std::os::unix::fs::PermissionsExt;
        let scope =
            std::env::temp_dir().join(format!("kitweft-worktrees-hook-{}", std::process::id()));
        let main = scope.join("main");
        fs::create_dir_all(&main).unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("a"), "base").unwrap();
        command(&main, &["add", "a"]);
        command(&main, &["commit", "-qm", "base"]);
        let hook = main.join(".git/hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\nexit 9\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let error = create(&main, "hook-failed").unwrap_err();
        assert!(error.contains("Git left a worktree at"), "{error}");
        assert!(
            list(&main)
                .unwrap()
                .iter()
                .any(|tree| tree.branch.as_deref() == Some("hook-failed") && !tree.owned)
        );
        fs::remove_dir_all(scope).unwrap();
    }
}
