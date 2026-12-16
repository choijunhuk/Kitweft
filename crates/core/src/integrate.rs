use crate::{git_actions, git_ops, terminal::Terminal, transcript::Transcript, worktrees};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

const LIMIT: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct Preview {
    pub base_branch: String,
    pub base_oid: String,
    pub target_branch: String,
    pub target_oid: String,
    pub merged_tree: Option<String>,
    pub details: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedStep {
    pub branch: String,
    pub oid: String,
    pub tree: String,
    pub commit: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedPreview {
    pub base_branch: String,
    pub base_oid: String,
    pub steps: Vec<OrderedStep>,
}
#[derive(Clone, Debug)]
pub struct OrderedTest {
    pub plan: OrderedPreview,
    pub run: SnapshotRun,
}
fn same_order(left: &OrderedPreview, right: &OrderedPreview) -> bool {
    left.base_branch == right.base_branch
        && left.base_oid == right.base_oid
        && left.steps.len() == right.steps.len()
        && left
            .steps
            .iter()
            .zip(&right.steps)
            .all(|(a, b)| a.branch == b.branch && a.oid == b.oid && a.tree == b.tree)
}

pub fn preview_ordered(root: &Path, branches: &[String]) -> Result<OrderedPreview, String> {
    if branches.len() < 2 || branches.len() > 8 {
        return Err("Choose 2 to 8 ordered local branches".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let first = preview(&root, &branches[0])?;
    let mut current = first.base_oid.clone();
    let mut steps = Vec::new();
    for branch in branches {
        if !seen.insert(branch) || branch == &first.base_branch {
            return Err("Duplicate or current branch in integration order".into());
        }
        let branch_preview = preview(&root, branch)?;
        if branch_preview.base_oid != first.base_oid
            || branch_preview.base_branch != first.base_branch
        {
            return Err("Base branch changed during preview".into());
        }
        let oid = branch_preview.target_oid;
        let merge = git(
            &root,
            &["merge-tree", "--write-tree", "--messages", &current, &oid],
        )?;
        if !merge.status.success() {
            return Err(format!(
                "Integration conflict at {branch}: {}",
                String::from_utf8_lossy(&merge.stdout)
                    .chars()
                    .take(4096)
                    .collect::<String>()
            ));
        }
        let tree = String::from_utf8(merge.stdout)
            .map_err(|_| "Non-UTF8 merge result")?
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if tree.is_empty() {
            return Err("Git omitted integration tree".into());
        }
        let commit = output(
            &root,
            &[
                "-c",
                "user.name=Kitweft Preview",
                "-c",
                "user.email=preview@kitweft.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit-tree",
                &tree,
                "-p",
                &current,
                "-p",
                &oid,
                "-m",
                "Temporary ordered integration",
            ],
        )?
        .trim()
        .to_owned();
        steps.push(OrderedStep {
            branch: branch.clone(),
            oid,
            tree,
            commit: commit.clone(),
        });
        current = commit;
    }
    Ok(OrderedPreview {
        base_branch: first.base_branch,
        base_oid: first.base_oid,
        steps,
    })
}

pub fn test_ordered(
    root: &Path,
    plan: &OrderedPreview,
    command: &str,
) -> Result<OrderedTest, String> {
    if command.trim().is_empty() || command.len() > 4096 || command.chars().any(char::is_control) {
        return Err("Enter one trusted test command".into());
    }
    let names = plan
        .steps
        .iter()
        .map(|s| s.branch.clone())
        .collect::<Vec<_>>();
    if !same_order(&preview_ordered(root, &names)?, plan) {
        return Err("Integration order changed. Preview again".into());
    }
    let mut run = run_snapshot(
        root,
        &plan.steps.last().ok_or("No integration steps")?.commit,
        command,
    )?;
    run.verified_at_finish &=
        preview_ordered(root, &names).is_ok_and(|fresh| same_order(&fresh, plan));
    Ok(OrderedTest {
        plan: plan.clone(),
        run,
    })
}

pub fn review_ordered_next(root: &Path, test: &OrderedTest) -> Result<MergeCandidate, String> {
    let last = test.plan.steps.last().ok_or("No integration steps")?;
    if root.canonicalize().map_err(|e| e.to_string())? != test.run.root
        || settings_ids(root)? != test.run.settings
        || !test.run.verified_at_finish
        || test.run.exit_code != Some(0)
        || test.run.timed_out
        || test.run.retained_path.is_some()
        || test.run.commit != last.commit
        || test.run.tree != last.tree
    {
        return Err("Ordered integration was not verified".into());
    }
    let names = test
        .plan
        .steps
        .iter()
        .map(|s| s.branch.clone())
        .collect::<Vec<_>>();
    if !same_order(&preview_ordered(root, &names)?, &test.plan) {
        return Err("Integration order changed. Re-test".into());
    }
    let first = &test.plan.steps[0];
    let review = git_ops::review(root, git_ops::Operation::Merge(first.branch.clone()))?;
    if review.branch != test.plan.base_branch
        || review.head != test.plan.base_oid
        || review.target_head != first.oid
    {
        return Err("First merge target changed".into());
    }
    Ok(MergeCandidate {
        root: test.run.root.clone(),
        settings: test.run.settings.clone(),
        ordered: Some(Box::new(test.plan.clone())),
        review,
        tree: first.tree.clone(),
    })
}

#[derive(Debug, Clone)]
pub struct TestResult {
    pub run_id: String,
    settings: SettingsIds,
    root: PathBuf,
    pub verified_at_finish: bool,
    pub base_oid: String,
    pub target_oid: String,
    pub merged_tree: String,
    pub test_commit: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub retained_path: Option<PathBuf>,
    pub timed_out: bool,
}

fn git(root: &Path, args: &[&str]) -> Result<Output, String> {
    if !root.join(".git").exists() {
        return Err("Select a Git worktree".into());
    }
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Could not start Git: {e}"))
}

fn output(root: &Path, args: &[&str]) -> Result<String, String> {
    let result = git(root, args)?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).trim().into());
    }
    String::from_utf8(result.stdout).map_err(|_| "Git returned non-UTF-8 data".into())
}

pub fn preview(root: &Path, target_branch: &str) -> Result<Preview, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if target_branch.is_empty()
        || target_branch.len() > 128
        || target_branch.chars().any(char::is_control)
    {
        return Err("Choose a local branch of at most 128 bytes".into());
    }
    output(&root, &["check-ref-format", "--branch", target_branch])?;
    let base_branch = output(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    let base_oid = output(&root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let refname = format!("refs/heads/{target_branch}^{{commit}}");
    let target_oid = output(&root, &["rev-parse", "--verify", &refname])?;
    let base_oid = base_oid.trim().to_owned();
    let target_oid = target_oid.trim().to_owned();
    let result = git(
        &root,
        &[
            "merge-tree",
            "--write-tree",
            "--messages",
            &base_oid,
            &target_oid,
        ],
    )?;
    let lines = String::from_utf8_lossy(&result.stdout);
    let tree = lines.lines().next().unwrap_or_default().trim();
    if result.status.success() && tree.is_empty() {
        return Err("Git omitted the integration tree".into());
    }
    if !result.status.success() && result.status.code() != Some(1) {
        return Err(String::from_utf8_lossy(&result.stderr).trim().into());
    }
    Ok(Preview {
        base_branch: base_branch.trim().to_owned(),
        base_oid,
        target_branch: target_branch.to_owned(),
        target_oid,
        merged_tree: result.status.success().then(|| tree.to_owned()),
        details: lines.chars().take(LIMIT).collect(),
    })
}

struct Scratch {
    root: PathBuf,
    dir: PathBuf,
    tree: PathBuf,
    expected_head: Option<String>,
    group: Option<u32>,
    settings: Option<SettingsIds>,
}

type SettingsIds = Vec<Option<String>>;

// Linked worktrees share repository settings. Keep only Git object IDs, never config contents.
fn settings_ids(tree: &Path) -> Result<SettingsIds, String> {
    let locations = output(
        tree,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "config",
            "--git-path",
            "config.worktree",
            "--git-path",
            "info/exclude",
            "--git-path",
            "info/attributes",
            "--git-path",
            "info/sparse-checkout",
        ],
    )?;
    if locations.lines().count() != 5 {
        return Err("Ambiguous Git settings paths".into());
    }
    locations
        .lines()
        .map(|location| {
            let path = Path::new(location);
            match path.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Ok(m) if m.is_file() && m.len() <= 4 * 1024 * 1024 => {
                    output(tree, &["hash-object", "--no-filters", "--", location]).map(Some)
                }
                _ => Err("Cannot verify local Git settings".into()),
            }
        })
        .collect()
}

#[cfg(unix)]
fn group_alive(pid: u32) -> bool {
    crate::terminal::group_present(pid).unwrap_or(true)
}

#[cfg(not(unix))]
fn group_alive(_: u32) -> bool {
    false
}

impl Scratch {
    fn new(root: &Path) -> Result<Self, String> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        for n in 0..8 {
            let dir = std::env::temp_dir().join(format!(
                "kitweft-integration-{}-{stamp}-{n}",
                std::process::id()
            ));
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&dir)
            };
            #[cfg(not(unix))]
            let created = fs::create_dir(&dir);
            match created {
                Ok(()) => {
                    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
                    return Ok(Self {
                        root: root.to_owned(),
                        tree: dir.join("tree"),
                        dir,
                        expected_head: None,
                        group: None,
                        settings: None,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Could not reserve integration workspace".into())
    }

    fn attach(&mut self, commit: &str) -> Result<(), String> {
        let hooks = if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        };
        let path = self.tree.to_str().ok_or("Integration path is not UTF-8")?;
        let result = git(
            &self.root,
            &[
                "-c", hooks, "worktree", "add", "--detach", "--", path, commit,
            ],
        )?;
        if !result.status.success() {
            return Err(format!(
                "Git could not prepare integration workspace at {path}. Inspect it before cleanup"
            ));
        }
        self.expected_head = Some(commit.to_owned());
        self.settings = Some(settings_ids(&self.tree)?);
        Ok(())
    }

    fn clean_up(&mut self) -> Result<Option<PathBuf>, String> {
        if self.expected_head.is_none() {
            if self.tree.exists() {
                return Ok(Some(self.tree.clone()));
            }
            let _ = fs::remove_dir(&self.dir);
            return Ok(None);
        }
        let safe =
            self.tree
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                && self.tree.canonicalize().ok().as_ref() == Some(&self.tree)
                && self.settings.as_ref().is_some_and(|before| {
                    settings_ids(&self.tree).is_ok_and(|after| &after == before)
                })
                && worktrees::list(&self.root).ok().is_some_and(|items| {
                    items.iter().any(|item| {
                        item.path == self.tree
                            && item.available
                            && item.branch.is_none()
                            && Some(&item.head) == self.expected_head.as_ref()
                    })
                })
                && !self.group.is_some_and(group_alive)
                && crate::git::require_visible_index(&self.tree).is_ok()
                && output(
                    &self.tree,
                    &[
                        "status",
                        "--porcelain=v1",
                        "-z",
                        "--ignored=matching",
                        "--ignore-submodules=none",
                        "--untracked-files=all",
                    ],
                )
                .is_ok_and(|s| s.is_empty());
        if !safe {
            self.expected_head = None;
            return Ok(Some(self.tree.clone()));
        }
        let path = self.tree.to_str().ok_or("Integration path is not UTF-8")?;
        let result = match git(&self.root, &["worktree", "remove", "--", path]) {
            Ok(result) => result,
            Err(error) => {
                self.expected_head = None;
                return Err(format!("{error} · inspect {}", self.tree.display()));
            }
        };
        if !result.status.success() {
            self.expected_head = None;
            return Ok(Some(self.tree.clone()));
        }
        self.expected_head = None;
        let _ = fs::remove_dir(&self.dir);
        Ok(None)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.clean_up();
    }
}

pub fn run_test(root: &Path, selected: &Preview, command: &str) -> Result<TestResult, String> {
    if command.trim().is_empty() || command.len() > 4096 || command.chars().any(char::is_control) {
        return Err("Enter one trusted test command of at most 4096 bytes".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let fresh = preview(&root, &selected.target_branch)?;
    let merged_tree = selected
        .merged_tree
        .as_ref()
        .ok_or("Resolve integration conflicts first")?;
    if fresh.merged_tree.as_ref() != Some(merged_tree)
        || fresh.base_branch != selected.base_branch
        || fresh.base_oid != selected.base_oid
        || fresh.target_oid != selected.target_oid
    {
        return Err("The branch changed. Preview integration again".into());
    }
    let commit = {
        let args = [
            "-c",
            "user.name=Kitweft Preview",
            "-c",
            "user.email=preview@kitweft.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            merged_tree,
            "-p",
            selected.base_oid.as_str(),
            "-p",
            selected.target_oid.as_str(),
            "-m",
            "Temporary integration test",
        ];
        output(&root, &args)?.trim().to_owned()
    };
    let run = run_snapshot(&root, &commit, command)?;
    let verified_at_finish = run.verified_at_finish
        && preview(&root, &selected.target_branch).is_ok_and(|end| {
            end.base_branch == selected.base_branch
                && end.base_oid == selected.base_oid
                && end.target_oid == selected.target_oid
                && end.merged_tree == selected.merged_tree
        });
    Ok(TestResult {
        run_id: run.run_id,
        settings: run.settings,
        root: run.root,
        verified_at_finish,
        base_oid: selected.base_oid.clone(),
        target_oid: selected.target_oid.clone(),
        merged_tree: merged_tree.clone(),
        test_commit: commit,
        output: run.output,
        retained_path: run.retained_path,
        timed_out: run.timed_out,
        exit_code: run.exit_code,
    })
}

#[derive(Clone, Debug)]
pub struct SnapshotRun {
    pub run_id: String,
    settings: SettingsIds,
    root: PathBuf,
    index: Option<git_actions::IndexReview>,
    pub commit: String,
    pub output: String,
    pub retained_path: Option<PathBuf>,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub verified_at_finish: bool,
    tree: String,
}

impl SnapshotRun {
    pub fn tree_id(&self) -> &str {
        &self.tree
    }
}

fn run_snapshot(root: &Path, commit: &str, command: &str) -> Result<SnapshotRun, String> {
    crate::policy::check(root, crate::policy::Action::Shell).map_err(|e| e.to_string())?;
    let origin = root.canonicalize().map_err(|e| e.to_string())?;
    let settings = settings_ids(&origin)?;
    let mut scratch = Scratch::new(root)?;
    let attempt = (|| -> Result<(Option<i32>, bool, Vec<u8>), String> {
        scratch.attach(commit)?;
        crate::git::require_visible_index(&scratch.tree)?;
        let mut terminal =
            Terminal::service(&scratch.tree, 120, 30, command).map_err(|e| e.to_string())?;
        scratch.group = Some(terminal.pid());
        let started = Instant::now();
        let mut bytes = Vec::new();
        loop {
            let data = terminal.read_available().map_err(|e| e.to_string())?;
            let remaining = LIMIT.saturating_sub(bytes.len());
            bytes.extend_from_slice(&data[..data.len().min(remaining)]);
            if let Some(status) = terminal.try_wait().map_err(|e| e.to_string())? {
                let tail = terminal.read_available().map_err(|e| e.to_string())?;
                let remaining = LIMIT.saturating_sub(bytes.len());
                bytes.extend_from_slice(&tail[..tail.len().min(remaining)]);
                break Ok((status.code(), false, bytes));
            }
            if started.elapsed() > Duration::from_secs(45) {
                terminal.stop().map_err(|e| e.to_string())?;
                break Ok((None, true, bytes));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    let (exit_code, timed_out, bytes) = match attempt {
        Ok(result) => result,
        Err(error) => {
            return Err(match scratch.clean_up() {
                Ok(Some(path)) => format!("{error} · inspect retained files at {}", path.display()),
                Ok(None) => error,
                Err(cleanup) => format!("{error} · cleanup failed: {cleanup}"),
            });
        }
    };
    // A zero exit alone cannot verify a different tree or a branch moved mid-test.
    let unchanged = exit_code == Some(0)
        && !timed_out
        && output(&scratch.tree, &["rev-parse", "HEAD"])
            .is_ok_and(|head| head.trim_end() == commit)
        && output(
            &scratch.tree,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--ignored=matching",
                "--ignore-submodules=none",
            ],
        )
        .is_ok_and(|status| status.is_empty());
    let retained_path = scratch.clean_up()?;
    let verified_at_finish = unchanged
        && retained_path.is_none()
        && settings_ids(&origin).is_ok_and(|ids| ids == settings);
    let mut transcript = Transcript::default();
    transcript.push(&bytes);
    Ok(SnapshotRun {
        root: origin,
        settings,
        run_id: scratch
            .dir
            .file_name()
            .ok_or("Missing run ID")?
            .to_string_lossy()
            .into_owned(),
        index: None,
        commit: commit.to_owned(),
        tree: output(
            root,
            &["rev-parse", "--verify", &format!("{commit}^{{tree}}")],
        )?
        .trim()
        .into(),
        verified_at_finish,
        exit_code,
        timed_out,
        retained_path,
        output: transcript
            .lines()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
    })
}

fn matches_index(root: &Path, review: &git_actions::IndexReview) -> Result<(), String> {
    crate::git::require_visible_index(root)?;
    if git_actions::review_index(root)? != *review
        || !output(
            root,
            &[
                "diff",
                "--name-only",
                "--no-ext-diff",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty()
        || !output(root, &["ls-files", "--others", "--exclude-standard"])?.is_empty()
    {
        return Err(
            "Branch, index or working files differ. Stage all test inputs and review again.".into(),
        );
    }
    Ok(())
}

pub fn test_index(
    root: &Path,
    review: &git_actions::IndexReview,
    command: &str,
) -> Result<SnapshotRun, String> {
    if command.trim().is_empty() || command.len() > 4096 || command.chars().any(char::is_control) {
        return Err("Enter one trusted test command of at most 4096 bytes".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    matches_index(&root, review)?;
    let mut args = vec![
        "-c",
        "user.name=Kitweft Preview",
        "-c",
        "user.email=preview@kitweft.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit-tree",
        &review.tree,
        "-m",
        "Staged snapshot test",
    ];
    if let Some(head) = &review.head {
        args.extend(["-p", head.as_str()]);
    }
    let commit = output(&root, &args)?;
    let mut run = run_snapshot(&root, commit.trim_end(), command)?;
    run.index = Some(review.clone());
    run.verified_at_finish &= run.tree == review.tree && matches_index(&root, review).is_ok();
    Ok(run)
}

pub fn validate_index_run(
    root: &Path,
    review: &git_actions::IndexReview,
    run: &SnapshotRun,
) -> Result<(), String> {
    if root.canonicalize().map_err(|e| e.to_string())? != run.root
        || settings_ids(root)? != run.settings
        || run.index.as_ref() != Some(review)
        || !run.verified_at_finish
        || run.tree != review.tree
        || run.timed_out
        || run.exit_code != Some(0)
        || run.retained_path.is_some()
    {
        return Err("This test does not cover the reviewed index".into());
    }
    matches_index(root, review)
}

#[derive(Debug, Clone)]
pub struct MergeCandidate {
    settings: SettingsIds,
    root: PathBuf,
    ordered: Option<Box<OrderedPreview>>,
    review: git_ops::Review,
    tree: String,
}
impl MergeCandidate {
    pub fn review(&self) -> &git_ops::Review {
        &self.review
    }
}

pub fn review_merge(
    root: &Path,
    plan: &Preview,
    test: &TestResult,
) -> Result<MergeCandidate, String> {
    if root.canonicalize().map_err(|e| e.to_string())? != test.root
        || settings_ids(root)? != test.settings
        || !test.verified_at_finish
        || test.exit_code != Some(0)
        || test.timed_out
        || test.retained_path.is_some()
        || plan.base_oid != test.base_oid
        || plan.target_oid != test.target_oid
        || plan.merged_tree.as_ref() != Some(&test.merged_tree)
    {
        return Err("No passing test for this integration snapshot".into());
    }
    let review = git_ops::review(root, git_ops::Operation::Merge(plan.target_branch.clone()))?;
    if review.branch != plan.base_branch
        || review.head != test.base_oid
        || review.target_head != test.target_oid
    {
        return Err("Branches changed. Re-test before merging.".into());
    }
    Ok(MergeCandidate {
        root: test.root.clone(),
        settings: test.settings.clone(),
        ordered: None,
        review,
        tree: test.merged_tree.clone(),
    })
}

/// Stage only. A merge commit remains a separate user decision.
pub fn stage_reviewed_merge(root: &Path, candidate: &MergeCandidate) -> Result<String, String> {
    if root.canonicalize().map_err(|e| e.to_string())? != candidate.root
        || settings_ids(root)? != candidate.settings
    {
        return Err("The reviewed worktree changed. Review and test again.".into());
    }
    if let Some(plan) = &candidate.ordered {
        let names = plan
            .steps
            .iter()
            .map(|step| step.branch.clone())
            .collect::<Vec<_>>();
        if !same_order(&preview_ordered(root, &names)?, plan) {
            return Err(
                "A branch in the integration order changed. Re-test before staging.".into(),
            );
        }
    }
    let review = &candidate.review;
    let now = preview(root, &review.target)?;
    if now.merged_tree.as_ref() != Some(&candidate.tree)
        || now.base_oid != review.head
        || now.base_branch != review.branch
        || now.target_oid != review.target_head
    {
        return Err("Integration changed. Re-test before merging.".into());
    }
    git_ops::begin(root, review)?;
    if output(root, &["rev-parse", "HEAD"])?.trim_end() != review.head {
        return Err(
            "HEAD changed during staging. Inspect the repository before continuing.".into(),
        );
    }
    if git_ops::progress(root)? == git_ops::Progress::Ready {
        return Ok("No pending merge. Check whether the branch was already integrated.".into());
    }
    crate::git::require_visible_index(root)?;
    let index = output(root, &["write-tree"])?;
    if index.trim_end() != candidate.tree
        || !output(root, &["diff", "--no-ext-diff", "--name-only"])?.is_empty()
        || !output(root, &["ls-files", "--others", "--exclude-standard"])?.is_empty()
    {
        return Err("Merge started but the result differs from the tested tree. Inspect Git operations before continuing.".into());
    }
    Ok(
        "Merge staged · index matches tested tree. Review in Git operations to continue or abort."
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn ordered_worktrees_test_full_tree_then_stage_only_first_branch() {
        let scope = std::env::temp_dir().join(format!(
            "kw-ordered-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let main = scope.join("main");
        let one = scope.join("one");
        let two = scope.join("two");
        fs::create_dir_all(&main).unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("base"), "base").unwrap();
        command(&main, &["add", "base"]);
        command(&main, &["commit", "-qm", "base"]);
        command(
            &main,
            &["worktree", "add", "-qb", "one", one.to_str().unwrap()],
        );
        command(
            &main,
            &["worktree", "add", "-qb", "two", two.to_str().unwrap()],
        );
        fs::write(one.join("first"), "one").unwrap();
        command(&one, &["add", "first"]);
        command(&one, &["commit", "-qm", "first"]);
        fs::write(two.join("second"), "two").unwrap();
        command(&two, &["add", "second"]);
        command(&two, &["commit", "-qm", "second"]);
        let original = command(&main, &["rev-parse", "HEAD"]);
        let plan = preview_ordered(&main, &["one".into(), "two".into()]).unwrap();
        assert_eq!(plan.steps.len(), 2);
        let tested = test_ordered(&main, &plan, "test -f first && test -f second").unwrap();
        assert!(tested.run.verified_at_finish);
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        let first = review_ordered_next(&main, &tested).unwrap();
        assert!(
            stage_reviewed_merge(&main, &first)
                .unwrap()
                .contains("index matches")
        );
        assert!(main.join("first").exists());
        assert!(!main.join("second").exists());
        git_ops::abort(&main).unwrap();
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        fs::write(two.join("later"), "changed").unwrap();
        command(&two, &["add", "later"]);
        command(&two, &["commit", "-qm", "later"]);
        assert!(review_ordered_next(&main, &tested).is_err());
        let stale = stage_reviewed_merge(&main, &first);
        let untouched = git_ops::progress(&main).unwrap() == git_ops::Progress::Ready
            && !main.join("first").exists()
            && command(&main, &["rev-parse", "HEAD"]) == original;
        fs::remove_dir_all(scope).unwrap();
        assert!(
            stale.is_err() && untouched,
            "stale ordered candidate was staged: {stale:?}"
        );
    }
    fn command(root: &Path, args: &[&str]) -> String {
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
        String::from_utf8_lossy(&result.stdout).into_owned()
    }
    #[cfg(unix)]
    #[test]
    fn shared_settings_drift_retains_the_checkout_and_invalidates_evidence() {
        let root = std::env::temp_dir().join(format!("kw-shared-config-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        command(&root, &["init", "-q"]);
        fs::write(root.join("sample"), "staged").unwrap();
        command(&root, &["add", "sample"]);
        let review = git_actions::review_index(&root).unwrap();
        for script in [
            "git config --local kitweft.fixture changed",
            "printf hidden >> \"$(git rev-parse --git-path info/exclude)\"",
        ] {
            let run = test_index(&root, &review, script).unwrap();
            assert_eq!(run.exit_code, Some(0));
            assert!(!run.verified_at_finish);
            let path = run.retained_path.unwrap();
            assert!(path.join("sample").exists());
            command(&root, &["worktree", "remove", path.to_str().unwrap()]);
            fs::remove_dir(path.parent().unwrap()).unwrap();
        }
        assert_eq!(
            command(&root, &["config", "--local", "kitweft.fixture"]).trim(),
            "changed"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn hidden_index_changes_never_certify_or_discard_work() {
        let root = std::env::temp_dir().join(format!("kw-hidden-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        command(&root, &["init", "-q"]);
        fs::write(root.join("sample"), "staged").unwrap();
        command(&root, &["add", "sample"]);
        let review = git_actions::review_index(&root).unwrap();
        let run = test_index(&root, &review, "exit 0").unwrap();
        for flag in ["assume-unchanged", "skip-worktree"] {
            command(&root, &["update-index", &format!("--{flag}"), "sample"]);
            fs::write(root.join("sample"), "hidden edit").unwrap();
            assert!(validate_index_run(&root, &review, &run).is_err());
            assert!(test_index(&root, &review, "exit 0").is_err());
            command(&root, &["update-index", &format!("--no-{flag}"), "sample"]);
            fs::write(root.join("sample"), "staged").unwrap();
            let test = test_index(
                &root,
                &review,
                &format!("git update-index --{flag} sample && printf hidden > sample"),
            )
            .unwrap();
            assert_eq!(test.exit_code, Some(0));
            assert!(!test.verified_at_finish);
            let kept = test.retained_path.unwrap();
            assert_eq!(fs::read_to_string(kept.join("sample")).unwrap(), "hidden");
            command(
                &root,
                &["worktree", "remove", "--force", kept.to_str().unwrap()],
            );
            fs::remove_dir(kept.parent().unwrap()).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn staged_test_is_bound_to_worktree_and_reviewed_index() {
        let root = std::env::temp_dir().join(format!("kw-index-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        command(&root, &["init", "-q"]);
        fs::write(root.join("sample"), "staged").unwrap();
        command(&root, &["add", "sample"]);
        let review = git_actions::review_index(&root).unwrap();
        let run = test_index(&root, &review, "test \"$(cat sample)\" = staged").unwrap();
        validate_index_run(&root, &review, &run).unwrap();
        let other = root.with_extension("other");
        fs::create_dir(&other).unwrap();
        command(&other, &["init", "-q"]);
        fs::write(other.join("sample"), "staged").unwrap();
        command(&other, &["add", "sample"]);
        assert_eq!(git_actions::review_index(&other).unwrap(), review);
        assert!(validate_index_run(&other, &review, &run).is_err());
        fs::remove_dir_all(other).unwrap();
        fs::write(root.join("extra"), "untracked").unwrap();
        assert!(validate_index_run(&root, &review, &run).is_err());
        assert!(test_index(&root, &review, "exit 0").is_err());
        fs::remove_file(root.join("extra")).unwrap();
        fs::write(root.join("sample"), "unstaged").unwrap();
        assert!(validate_index_run(&root, &review, &run).is_err());
        command(&root, &["add", "sample"]);
        let next = git_actions::review_index(&root).unwrap();
        assert!(validate_index_run(&root, &next, &run).is_err());
        let failed = test_index(&root, &next, "exit 1").unwrap();
        assert_ne!(run.run_id, failed.run_id);
        assert!(!failed.verified_at_finish);
        assert_eq!(fs::read_to_string(root.join("sample")).unwrap(), "unstaged");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn clean_integration_keeps_live_branch_and_existing_worktrees() {
        let scope =
            std::env::temp_dir().join(format!("kitweft-integration-test-{}", std::process::id()));
        let main = scope.join("main");
        let other = scope.join("existing");
        fs::create_dir_all(&main).unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("a"), "one\n").unwrap();
        fs::write(main.join("b"), "one\n").unwrap();
        command(&main, &["add", "."]);
        command(&main, &["commit", "-qm", "base"]);
        command(
            &main,
            &["worktree", "add", "-qb", "topic", other.to_str().unwrap()],
        );
        fs::write(main.join("a"), "main\n").unwrap();
        command(&main, &["commit", "-qam", "main"]);
        fs::write(other.join("b"), "topic\n").unwrap();
        command(&other, &["commit", "-qam", "topic"]);
        let original = command(&main, &["rev-parse", "HEAD"]);
        let plan = preview(&main, "topic").unwrap();
        assert!(plan.merged_tree.is_some());
        let result = run_test(
            &main,
            &plan,
            "test \"$(cat a)\" = main && test \"$(cat b)\" = topic && printf '\\033[31mINTEGRATION_OK\\033[0m'",
        )
        .unwrap();
        assert_eq!(result.exit_code, Some(0));
        assert!(result.output.contains("INTEGRATION_OK"));
        assert!(!result.output.contains('\u{1b}'));
        assert!(result.retained_path.is_none());
        assert!(result.verified_at_finish);
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        assert!(other.join("b").exists());
        let candidate = review_merge(&main, &plan, &result).unwrap();
        let config = main.join(".git/config");
        let saved = fs::read(&config).unwrap();
        command(&main, &["config", "--local", "kitweft.fixture", "changed"]);
        assert!(review_merge(&main, &plan, &result).is_err());
        assert!(stage_reviewed_merge(&main, &candidate).is_err());
        fs::write(config, saved).unwrap();
        fs::write(main.join("untracked"), "keep").unwrap();
        assert!(stage_reviewed_merge(&main, &candidate).is_err());
        assert_eq!(fs::read_to_string(main.join("untracked")).unwrap(), "keep");
        fs::remove_file(main.join("untracked")).unwrap();
        assert!(
            stage_reviewed_merge(&main, &candidate)
                .unwrap()
                .contains("index matches")
        );
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        git_ops::abort(&main).unwrap();
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        let committed = run_test(
            &main,
            &plan,
            "git -c commit.gpgsign=false commit --allow-empty -qm keep",
        )
        .unwrap();
        assert_eq!(committed.exit_code, Some(0));
        assert!(!committed.verified_at_finish);
        let path = committed.retained_path.unwrap();
        assert_ne!(
            command(&path, &["rev-parse", "HEAD"]).trim(),
            committed.test_commit
        );
        assert_eq!(command(&path, &["log", "-1", "--format=%s"]).trim(), "keep");
        command(&main, &["worktree", "remove", path.to_str().unwrap()]);
        fs::remove_dir(path.parent().unwrap()).unwrap();
        let retained = run_test(&main, &plan, "printf user-generated > generated.txt").unwrap();
        assert!(!retained.verified_at_finish);
        let retained_path = retained.retained_path.unwrap();
        assert_eq!(
            fs::read_to_string(retained_path.join("generated.txt")).unwrap(),
            "user-generated"
        );
        assert!(!main.join("generated.txt").exists());
        fs::remove_file(retained_path.join("generated.txt")).unwrap();
        command(
            &main,
            &["worktree", "remove", retained_path.to_str().unwrap()],
        );
        fs::remove_dir(retained_path.parent().unwrap()).unwrap();
        let failure = run_test(&main, &plan, "exit 7").unwrap();
        assert_eq!(failure.exit_code, Some(7));
        assert!(!failure.verified_at_finish && failure.retained_path.is_none());
        assert!(review_merge(&main, &plan, &failure).is_err());
        let moved = run_test(&main, &plan, "git update-ref refs/heads/topic HEAD").unwrap();
        assert_eq!(moved.exit_code, Some(0));
        assert!(!moved.verified_at_finish);
        assert_eq!(command(&main, &["rev-parse", "HEAD"]), original);
        command(&main, &["update-ref", "refs/heads/topic", &plan.target_oid]);
        fs::write(main.join("a"), "new base\n").unwrap();
        command(&main, &["commit", "-qam", "advance base"]);
        assert!(stage_reviewed_merge(&main, &candidate).is_err());
        assert!(run_test(&main, &plan, "echo never").is_err());
        fs::remove_dir_all(scope).unwrap();
    }

    #[test]
    fn conflicting_or_stale_branches_do_not_start_test() {
        let scope = std::env::temp_dir().join(format!(
            "kitweft-integration-conflict-{}",
            std::process::id()
        ));
        let main = scope.join("main");
        fs::create_dir_all(&main).unwrap();
        command(&main, &["init", "-q"]);
        command(&main, &["config", "user.name", "Test"]);
        command(&main, &["config", "user.email", "test@example.invalid"]);
        fs::write(main.join("a"), "base\n").unwrap();
        command(&main, &["add", "a"]);
        command(&main, &["commit", "-qm", "base"]);
        command(&main, &["branch", "topic"]);
        let original_branch = command(&main, &["symbolic-ref", "--short", "HEAD"]);
        fs::write(main.join("a"), "main\n").unwrap();
        command(&main, &["commit", "-qam", "main"]);
        let stale = preview(&main, "topic").unwrap();
        command(&main, &["switch", "topic"]);
        fs::write(main.join("a"), "topic\n").unwrap();
        command(&main, &["commit", "-qam", "topic"]);
        command(&main, &["switch", original_branch.trim()]);
        let conflict = preview(&main, "topic").unwrap();
        assert!(conflict.merged_tree.is_none());
        assert!(run_test(&main, &stale, "echo never").is_err());
        assert!(run_test(&main, &conflict, "echo never").is_err());
        fs::remove_dir_all(scope).unwrap();
    }
}
