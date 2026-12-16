pub mod assets;
pub mod batch;
pub mod ci;
pub mod overlap;
pub mod trace;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: u64 = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(45);

fn capture<R: Read + Send + 'static>(mut stream: R, limit: u64) -> Receiver<io::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut data = Vec::new();
        let result = stream
            .by_ref()
            .take(limit + 1)
            .read_to_end(&mut data)
            .and_then(|_| io::copy(&mut stream, &mut io::sink()).map(|_| data));
        let _ = sender.send(result);
    });
    receiver
}

#[cfg(test)]
pub(crate) fn gh_executable(root: &Path) -> Result<PathBuf, String> {
    let mock = std::env::var_os("KITWEFT_GH_MOCK_BIN").ok_or("Test gh fixture required")?;
    let candidate = PathBuf::from(mock)
        .join("gh")
        .canonicalize()
        .map_err(|_| "Test gh fixture missing".to_string())?;
    if !candidate.is_file() || candidate.starts_with(root) {
        return Err("Invalid test gh fixture".into());
    }
    Ok(candidate)
}

#[cfg(not(test))]
pub(crate) fn gh_executable(root: &Path) -> Result<PathBuf, String> {
    let mut paths = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .filter(|p| p.is_absolute())
                .map(|dir| dir.join(if cfg!(windows) { "gh.exe" } else { "gh" }))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join(".local/bin/gh"));
    }
    paths.extend(["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh"].map(PathBuf::from));
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    paths
        .into_iter()
        .filter_map(|p| p.canonicalize().ok())
        .find(|p| p.is_file() && !p.starts_with(&root))
        .ok_or("GitHub CLI is unavailable outside this workspace".into())
}

fn run(program: &str, root: &Path, args: &[OsString]) -> Result<Vec<u8>, String> {
    run_with_timeout(program, root, args, TIMEOUT)
}

fn run_with_timeout(
    program: &str,
    root: &Path,
    args: &[OsString],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let executable = if program == "gh" {
        crate::policy::check(root, crate::policy::Action::RemoteAccess)
            .map_err(|e| e.to_string())?;
        gh_executable(root)?
    } else {
        PathBuf::from(program)
    };
    let mut cmd = Command::new(executable);
    cmd.current_dir(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GH_PROMPT_DISABLED", "1")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if program == "gh" {
        cmd.env("GH_HOST", "github.com");
    }
    run_command(program, cmd, timeout, LIMIT)
}

pub(crate) fn run_command(
    program: &str,
    mut cmd: Command,
    timeout: Duration,
    limit: u64,
) -> Result<Vec<u8>, String> {
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {program}: {e}"))?;
    let stdout = capture(child.stdout.take().expect("piped stdout"), limit);
    let stderr = capture(child.stderr.take().expect("piped stderr"), LIMIT);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            {
                let group = -(child.id() as i32);
                // The child was spawned as the leader of this private process group.
                unsafe { libc::kill(group, libc::SIGTERM) };
                thread::sleep(Duration::from_millis(150));
                unsafe { libc::kill(group, libc::SIGKILL) };
            }
            #[cfg(windows)]
            {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &child.id().to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{program} timed out. Inspect the destination before retrying."
            ));
        }
        thread::sleep(Duration::from_millis(25));
    };
    let out = stdout
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Output pipe stayed open after process exit")?
        .map_err(|e| e.to_string())?;
    let err = stderr
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Error pipe stayed open after process exit")?
        .map_err(|e| e.to_string())?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&err);
        let safe = detail
            .split_whitespace()
            .map(|part| if part.contains("://") { "[URL]" } else { part })
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!("{program} failed ({status}): {safe}"));
    }
    Ok(if out.len() as u64 > limit {
        out[..limit as usize].to_vec()
    } else {
        out
    })
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    if !root.join(".git").exists() {
        return Err("Select a Git repository root".into());
    }
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    run("git", root, &args).map(|v| String::from_utf8_lossy(&v).trim().to_owned())
}

/// Clone into a new path. Existing files and directories are never replaced.
pub fn clone_repo(remote: &str, dest: &Path) -> Result<String, String> {
    if remote.trim().is_empty() || remote.starts_with('-') || remote.chars().any(char::is_control) {
        return Err("Invalid remote URL or path".into());
    }
    if remote.starts_with("http")
        && remote
            .split("//")
            .nth(1)
            .and_then(|part| part.split('/').next())
            .is_some_and(|authority| authority.contains('@'))
    {
        return Err("Credentials in the URL are not supported".into());
    }
    if dest.exists() || dest.symlink_metadata().is_ok() {
        return Err("Clone destination already exists".into());
    }
    let parent = dest.parent().ok_or("Clone destination has no parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    if !parent.is_dir() {
        return Err("Clone destination parent does not exist".into());
    }
    crate::policy::check(parent, crate::policy::Action::RemoteAccess).map_err(|e| e.to_string())?;
    let args = [
        OsString::from("clone"),
        OsString::from("--"),
        OsString::from(remote),
        dest.file_name()
            .ok_or("Clone destination needs a name")?
            .to_owned(),
    ];
    run_with_timeout("git", parent, &args, Duration::from_secs(30 * 60)).map_err(|error| {
        format!(
            "{error} Partial clone files may remain at {}",
            dest.display()
        )
    })?;
    Ok(dest.display().to_string())
}

pub fn fetch(root: &Path) -> Result<String, String> {
    origin_url(root)?;
    crate::policy::check(root, crate::policy::Action::RemoteAccess).map_err(|e| e.to_string())?;
    git(root, &["fetch", "--no-recurse-submodules", "origin"])
}

pub fn pull_ff(root: &Path) -> Result<String, String> {
    origin_url(root)?;
    crate::policy::check(root, crate::policy::Action::RemoteAccess).map_err(|e| e.to_string())?;
    crate::git::require_visible_index(root)?;
    git(
        root,
        &[
            "pull",
            "--ff-only",
            "--no-autostash",
            "--no-stat",
            "--no-recurse-submodules",
            "origin",
        ],
    )
}

pub fn push(root: &Path) -> Result<String, String> {
    let reviewed = push_target(root)?;
    push_reviewed(root, &reviewed)
}

fn push_details(root: &Path) -> Result<(String, String, String), String> {
    origin_url(root)?;
    let branch = git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    let urls = git(root, &["remote", "get-url", "--push", "--all", "origin"])?;
    let mut urls = urls.lines();
    let url = urls
        .next()
        .filter(|url| !url.is_empty())
        .ok_or("No push URL for origin")?;
    if urls.next().is_some() {
        return Err("Multiple push destinations need separate review".into());
    }
    validate_push_url(url)?;
    Ok((branch, head, url.to_string()))
}

pub fn push_target(root: &Path) -> Result<String, String> {
    let (branch, head, url) = push_details(root)?;
    Ok(format_target(&branch, &head, &url))
}

fn validate_push_url(url: &str) -> Result<(), String> {
    if url.starts_with('-') || url.contains(['?', '#']) || url.chars().any(char::is_control) {
        return Err("Push URL contains unsupported options".into());
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let authority = rest.split('/').next().unwrap_or_default();
        if let Some((user, _)) = authority.rsplit_once('@')
            && (!scheme.eq_ignore_ascii_case("ssh") || user.contains([':', '@', '%']))
        {
            return Err("Remove embedded credentials before reviewing a push".into());
        }
    }
    Ok(())
}

fn format_target(branch: &str, head: &str, url: &str) -> String {
    format!("origin/{branch} · {head} · {url}")
}

pub fn push_reviewed(root: &Path, expected: &str) -> Result<String, String> {
    crate::policy::check(root, crate::policy::Action::Transfer).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteAccess).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    let (branch, head, url) = push_details(root)?;
    if format_target(&branch, &head, &url) != expected {
        return Err("Push target or HEAD changed. Review again.".into());
    }
    git(
        root,
        &[
            "push",
            "--no-follow-tags",
            "--",
            &url,
            &format!("{head}:refs/heads/{branch}"),
        ],
    )
}

pub(crate) fn github_slug(url: &str) -> Result<String, String> {
    let path = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .ok_or("Origin is not a supported github.com URL")?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (Some(owner), Some(repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("Origin must identify one GitHub repository".into());
    };
    if [owner, repo].iter().any(|part| {
        part.is_empty()
            || *part == "."
            || *part == ".."
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    }) {
        return Err("Origin contains an invalid GitHub repository name".into());
    }
    Ok(format!("github.com/{owner}/{repo}"))
}

fn selected_github_repo(root: &Path) -> Result<String, String> {
    github_slug(&origin_url(root)?)
}

pub(crate) fn release_read(root: &Path, endpoint: &str, raw: bool) -> io::Result<Vec<u8>> {
    github_read(root, endpoint, raw, None)
}
pub(crate) fn github_read(
    root: &Path,
    endpoint: &str,
    raw: bool,
    filter: Option<&str>,
) -> io::Result<Vec<u8>> {
    let mut args: Vec<OsString> = vec![
        "api".into(),
        "--method".into(),
        "GET".into(),
        endpoint.into(),
    ];
    if raw {
        args.extend([
            "-H".into(),
            "Accept: application/vnd.github.raw+json".into(),
        ]);
    }
    if let Some(filter) = filter {
        args.extend(["--jq".into(), filter.into()]);
    }
    let bytes = run("gh", root, &args).map_err(|_| {
        io::Error::other("GitHub data unavailable. Check repository access and CLI login.")
    })?;
    if bytes.len() as u64 >= LIMIT {
        return Err(io::Error::other(
            "GitHub response exceeds the inspection limit",
        ));
    }
    Ok(bytes)
}

fn gh_json(root: &Path, args: &[&str]) -> Result<Value, String> {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    let result = run("gh", root, &args)?;
    let value: Value = serde_json::from_slice(&result)
        .map_err(|_| "GitHub returned invalid or truncated JSON".to_string())?;
    if !value.is_array() {
        return Err("GitHub returned an unexpected response".into());
    }
    Ok(value)
}

fn account_overview(selected: &str, user: &Value, orgs: &Value) -> Result<Value, String> {
    let login = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub account identity unavailable")?;
    let organizations = orgs
        .as_array()
        .ok_or("GitHub organizations unavailable")?
        .iter()
        .filter_map(|org| org["login"].as_str())
        .take(100)
        .collect::<Vec<_>>();
    let owner = selected
        .strip_prefix("github.com/")
        .and_then(|s| s.split('/').next())
        .ok_or("Invalid selected repository")?;
    Ok(
        json!({"login":login,"repository":selected,"organizations":organizations,
        "ownerMatchesAccount":owner.eq_ignore_ascii_case(login),
        "ownerMatchesOrganization":organizations.iter().any(|org| org.eq_ignore_ascii_case(owner))}),
    )
}

/// Existing gh authentication only. The selected repository is never switched.
pub fn github_account_overview(root: &Path) -> Result<Value, String> {
    let selected = selected_github_repo(root)?;
    let user_bytes = run("gh", root, &["api".into(), "user".into()])?;
    let user: Value =
        serde_json::from_slice(&user_bytes).map_err(|_| "GitHub account response invalid")?;
    let orgs_bytes = run("gh", root, &["api".into(), "user/orgs?per_page=100".into()])?;
    let orgs: Value =
        serde_json::from_slice(&orgs_bytes).map_err(|_| "GitHub organization response invalid")?;
    account_overview(&selected, &user, &orgs)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateKind {
    Issue,
    PullRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateReview {
    pub kind: CreateKind,
    pub repository: String,
    pub login: String,
    pub branch: String,
    pub head: String,
    pub workspace: String,
    pub base: String,
    pub title: String,
    pub body: String,
}

pub fn review_create(
    root: &Path,
    kind: CreateKind,
    title: &str,
    body: &str,
) -> Result<CreateReview, String> {
    if title.trim().is_empty()
        || title.chars().count() > 256
        || title.chars().any(char::is_control)
        || body.len() > 16 * 1024
        || body.contains('\0')
    {
        return Err("Use a one-line title of at most 256 characters and body below 16 KiB".into());
    }
    let repository = selected_github_repo(root)?;
    let account = github_account_overview(root)?;
    let login = account["login"]
        .as_str()
        .ok_or("GitHub account unavailable")?
        .to_owned();
    let branch = match git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(branch) => branch,
        Err(_) if kind == CreateKind::Issue => "(detached)".into(),
        Err(error) => return Err(error),
    };
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    let workspace = git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let repo_path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid GitHub repository")?;
    let response = run(
        "gh",
        root,
        &["api".into(), format!("repos/{repo_path}").into()],
    )?;
    let metadata: Value =
        serde_json::from_slice(&response).map_err(|_| "Repository metadata invalid")?;
    let base = metadata["default_branch"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Default branch unavailable")?
        .to_owned();
    if kind == CreateKind::PullRequest && branch == base {
        return Err("Choose a feature branch for a pull request".into());
    }
    if kind == CreateKind::PullRequest {
        let encoded = branch
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                    (byte as char).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect::<String>();
        let ref_path = format!("repos/{repo_path}/git/ref/heads/{encoded}");
        let response = run("gh", root, &["api".into(), ref_path.into()])?;
        let remote: Value =
            serde_json::from_slice(&response).map_err(|_| "Remote branch response invalid")?;
        if remote["object"]["sha"].as_str() != Some(head.as_str()) {
            return Err("Remote branch differs from reviewed commit. Push and review again".into());
        }
    }
    Ok(CreateReview {
        kind,
        repository,
        login,
        branch,
        head,
        workspace,
        base,
        title: title.trim().into(),
        body: body.into(),
    })
}

pub fn create_reviewed(root: &Path, expected: &CreateReview) -> Result<String, String> {
    crate::policy::check(root, crate::policy::Action::Transfer).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    let current = review_create(root, expected.kind.clone(), &expected.title, &expected.body)?;
    if current != *expected {
        return Err("GitHub target, account or workspace changed. Review again".into());
    }
    let mut args: Vec<OsString> = match expected.kind {
        CreateKind::Issue => vec!["issue".into(), "create".into()],
        CreateKind::PullRequest => vec!["pr".into(), "create".into()],
    };
    args.extend([
        "-R".into(),
        expected.repository.clone().into(),
        "--title".into(),
        expected.title.clone().into(),
        "--body".into(),
        expected.body.clone().into(),
    ]);
    if expected.kind == CreateKind::PullRequest {
        args.extend([
            "--base".into(),
            expected.base.clone().into(),
            "--head".into(),
            expected.branch.clone().into(),
        ]);
    }
    let output = run("gh", root, &args)?;
    Ok(String::from_utf8_lossy(&output)
        .chars()
        .take(1024)
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewAction {
    Rerun,
    Cancel,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionReview {
    pub action: ReviewAction,
    pub repository: String,
    pub login: String,
    pub id: u64,
    pub body: String,
    pub observed: Value,
}

pub fn review_action(
    root: &Path,
    action: ReviewAction,
    id: u64,
    body: &str,
) -> Result<ActionReview, String> {
    if id == 0
        || (action == ReviewAction::Comment
            && (body.trim().is_empty() || body.len() > 16 * 1024 || body.contains('\0')))
    {
        return Err("Select a valid run or PR and a comment below 16 KiB".into());
    }
    let repository = selected_github_repo(root)?;
    let login = github_account_overview(root)?["login"]
        .as_str()
        .ok_or("GitHub account unavailable")?
        .to_owned();
    let repo_path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let path = match action {
        ReviewAction::Comment => format!("repos/{repo_path}/pulls/{id}"),
        _ => format!("repos/{repo_path}/actions/runs/{id}"),
    };
    let response = run("gh", root, &["api".into(), path.into()])?;
    let observed: Value =
        serde_json::from_slice(&response).map_err(|_| "GitHub target response invalid")?;
    if observed["id"].as_u64() != Some(id) && observed["number"].as_u64() != Some(id) {
        return Err("GitHub target ID mismatch".into());
    }
    let state = observed["status"]
        .as_str()
        .or_else(|| observed["state"].as_str())
        .unwrap_or("");
    let allowed = match action {
        ReviewAction::Rerun => state == "completed",
        ReviewAction::Cancel => matches!(state, "queued" | "in_progress" | "waiting" | "pending"),
        ReviewAction::Comment => state == "open",
    };
    if !allowed {
        return Err("GitHub target is not in a state for this action".into());
    }
    let observed = match action {
        ReviewAction::Comment => {
            json!({"number":id,"state":state,"head_sha":observed["head"]["sha"]})
        }
        _ => json!({"id":id,"status":state,"head_sha":observed["head_sha"]}),
    };
    Ok(ActionReview {
        action,
        repository,
        login,
        id,
        body: body.into(),
        observed,
    })
}

pub fn apply_action(root: &Path, expected: &ActionReview) -> Result<String, String> {
    crate::policy::check(root, crate::policy::Action::Transfer).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    let current = review_action(root, expected.action.clone(), expected.id, &expected.body)?;
    if current != *expected {
        return Err("Account, repository or target status changed. Review again".into());
    }
    let repo_path = expected
        .repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let path = match expected.action {
        ReviewAction::Rerun => format!("repos/{repo_path}/actions/runs/{}/rerun", expected.id),
        ReviewAction::Cancel => format!("repos/{repo_path}/actions/runs/{}/cancel", expected.id),
        ReviewAction::Comment => format!("repos/{repo_path}/pulls/{}/reviews", expected.id),
    };
    let mut args: Vec<OsString> = vec!["api".into(), "--method".into(), "POST".into(), path.into()];
    if expected.action == ReviewAction::Comment {
        args.extend([
            "-f".into(),
            "event=COMMENT".into(),
            "-f".into(),
            format!("body={}", expected.body).into(),
        ]);
    }
    let response = run("gh", root, &args)?;
    Ok(String::from_utf8_lossy(&response)
        .chars()
        .take(1024)
        .collect())
}

/// Read Issues, Releases and notifications for the selected github.com origin.
pub fn github_inbox(root: &Path) -> Result<Value, String> {
    let selected = selected_github_repo(root)?;
    let path = selected.strip_prefix("github.com/").unwrap();
    let notifications = format!("repos/{path}/notifications?per_page=20");
    let (issues, issues_error) = match gh_json(
        root,
        &[
            "issue",
            "list",
            "-R",
            &selected,
            "--state",
            "open",
            "--limit",
            "20",
            "--json",
            "number,title,state,url,updatedAt",
        ],
    ) {
        Ok(items) => (items, None),
        Err(reason) => (json!([]), Some(reason)),
    };
    let (releases, releases_error) = match gh_json(
        root,
        &[
            "release",
            "list",
            "-R",
            &selected,
            "--limit",
            "20",
            "--json",
            "tagName,name,isLatest,isPrerelease,publishedAt",
        ],
    ) {
        Ok(items) => (items, None),
        Err(reason) => (json!([]), Some(reason)),
    };
    let (alerts, alert_error) = match gh_json(root, &["api", "--method", "GET", &notifications]) {
        Ok(items) => (items, None),
        Err(reason) => (json!([]), Some(reason)),
    };
    Ok(
        json!({"issues":issues,"releases":releases,"notifications":alerts,"notificationsError":alert_error,"issuesError":issues_error,"releasesError":releases_error}),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueTarget {
    pub root: PathBuf,
    pub repository: String,
    pub head: String,
    pub issue: u64,
}

impl IssueTarget {
    pub fn validate(&self, root: &Path) -> io::Result<()> {
        if root.canonicalize()? != self.root
            || selected_github_repo(root).as_ref() != Ok(&self.repository)
            || git(root, &["rev-parse", "--verify", "HEAD"]).as_ref() != Ok(&self.head)
        {
            return Err(io::Error::other(
                "Issue worktree, origin or commit changed. Review the issue again.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueHandoff {
    pub root: PathBuf,
    pub repository: String,
    pub account: String,
    pub issue: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub head: String,
}

pub fn review_issue_handoff(root: &Path, issue: u64) -> Result<IssueHandoff, String> {
    if issue == 0 {
        return Err("Select a valid issue".into());
    }
    let repository = selected_github_repo(root)?;
    let account_response = run("gh", root, &["api".into(), "user".into()])?;
    let account_value: Value =
        serde_json::from_slice(&account_response).map_err(|_| "GitHub account response invalid")?;
    let account = account_value["login"]
        .as_str()
        .ok_or("GitHub account unavailable")?
        .to_owned();
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let response = run(
        "gh",
        root,
        &["api".into(), format!("repos/{path}/issues/{issue}").into()],
    )?;
    let value: Value = serde_json::from_slice(&response).map_err(|_| "Issue response invalid")?;
    if value["number"].as_u64() != Some(issue)
        || value["state"].as_str() != Some("open")
        || value.get("pull_request").is_some()
    {
        return Err("Select an open issue in this repository".into());
    }
    let title = value["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Issue title unavailable")?
        .to_owned();
    let body = value["body"].as_str().unwrap_or("").to_owned();
    if title.len() > 4096 || body.len() > 128 * 1024 {
        return Err("Issue text exceeds preview limit".into());
    }
    let url = value["html_url"]
        .as_str()
        .filter(|s| s.eq_ignore_ascii_case(&format!("https://{repository}/issues/{issue}")))
        .ok_or("Issue URL mismatch")?
        .to_owned();
    Ok(IssueHandoff {
        root: root.canonicalize().map_err(|e| e.to_string())?,
        repository,
        account,
        issue,
        title,
        body,
        url,
        head,
    })
}

pub fn confirm_issue_handoff(root: &Path, expected: &IssueHandoff) -> Result<IssueHandoff, String> {
    let current = review_issue_handoff(root, expected.issue)?;
    if current != *expected {
        return Err("Issue, account, repository or HEAD changed. Review again".into());
    }
    Ok(current)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}
impl MergeMethod {
    fn api_name(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeReview {
    pub repository: String,
    pub account: String,
    pub number: u64,
    pub title: String,
    pub head_sha: String,
    pub base: String,
    pub method: MergeMethod,
}

pub fn review_merge(root: &Path, number: u64, method: MergeMethod) -> Result<MergeReview, String> {
    if number == 0 {
        return Err("Select a valid pull request".into());
    }
    let repository = selected_github_repo(root)?;
    let account_response = run("gh", root, &["api".into(), "user".into()])?;
    let account_value: Value =
        serde_json::from_slice(&account_response).map_err(|_| "GitHub account response invalid")?;
    let account = account_value["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub account unavailable")?
        .to_owned();
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let response = run(
        "gh",
        root,
        &["api".into(), format!("repos/{path}/pulls/{number}").into()],
    )?;
    let pr: Value =
        serde_json::from_slice(&response).map_err(|_| "Pull request response invalid")?;
    if pr["number"].as_u64() != Some(number)
        || pr["state"].as_str() != Some("open")
        || pr["draft"].as_bool() != Some(false)
    {
        return Err("Pull request is not confirmed mergeable and open".into());
    }
    if pr["mergeable"].is_null() {
        return Err("GitHub is calculating mergeability. Review again shortly".into());
    }
    if pr["mergeable"].as_bool() != Some(true) {
        return Err("Pull request is not confirmed mergeable and open".into());
    }
    let head_sha = pr["head"]["sha"]
        .as_str()
        .filter(|sha| matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Pull request head SHA invalid")?
        .to_owned();
    let base = pr["base"]["ref"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Pull request base unavailable")?
        .to_owned();
    let title = pr["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Pull request title unavailable")?
        .to_owned();
    Ok(MergeReview {
        repository,
        account,
        number,
        title,
        head_sha,
        base,
        method,
    })
}

pub fn merge_reviewed(root: &Path, expected: &MergeReview) -> Result<String, String> {
    crate::policy::check(root, crate::policy::Action::Transfer).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    if review_merge(root, expected.number, expected.method)? != *expected {
        return Err("Pull request, account or target changed. Review merge again".into());
    }
    let path = expected
        .repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let args: Vec<OsString> = vec![
        "api".into(),
        "--method".into(),
        "PUT".into(),
        format!("repos/{path}/pulls/{}/merge", expected.number).into(),
        "-f".into(),
        format!("sha={}", expected.head_sha).into(),
        "-f".into(),
        format!("merge_method={}", expected.method.api_name()).into(),
    ];
    let response = run("gh", root, &args)?;
    let result: Value = serde_json::from_slice(&response).map_err(|_| "Merge response invalid")?;
    if result["merged"].as_bool() != Some(true) {
        return Err("GitHub did not confirm the merge".into());
    }
    let commit = result["sha"].as_str().ok_or("Merged commit unavailable")?;
    Ok(format!(
        "Merged PR #{} at {}. Deployment status unknown",
        expected.number, commit
    ))
}

/// Retrieve a single Actions log after validating its run ID in the same repository.
pub fn github_run_log(root: &Path, run_id: u64) -> Result<String, String> {
    if run_id == 0 {
        return Err("Select a valid Actions run".into());
    }
    let selected = selected_github_repo(root)?;
    let id = run_id.to_string();
    let args = ["run", "view", &id, "-R", &selected, "--log"].map(OsString::from);
    let data = run("gh", root, &args)?;
    let mut text = String::from_utf8_lossy(&data).into_owned();
    if data.len() >= LIMIT as usize {
        text.push_str("\n[Log may be truncated after 512 KiB]\n")
    }
    Ok(text)
}

/// Read PRs and Actions for the selected github.com origin.
pub fn github_status(root: &Path) -> Result<Value, String> {
    let selected = selected_github_repo(root)?;
    let prs = gh_json(
        root,
        &[
            "pr",
            "list",
            "-R",
            &selected,
            "--limit",
            "20",
            "--json",
            "number,title,state,headRefName,headRefOid,url",
        ],
    )?;
    let runs = gh_json(
        root,
        &[
            "run",
            "list",
            "-R",
            &selected,
            "--limit",
            "20",
            "--json",
            "databaseId,status,conclusion,headBranch,headSha,url",
        ],
    )?;
    Ok(json!({"repository":selected,"pullRequests":prs,"runs":runs}))
}

/// Read-only delivery history. A deployment is tied only to its reported SHA.
pub fn github_delivery_status(root: &Path) -> Result<Value, String> {
    let repository = selected_github_repo(root)?;
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let deployments = gh_json(
        root,
        &[
            "api",
            "--method",
            "GET",
            &format!("repos/{path}/deployments?per_page=10"),
        ],
    )?;
    let releases = gh_json(
        root,
        &[
            "api",
            "--method",
            "GET",
            &format!("repos/{path}/releases?per_page=10"),
        ],
    )?;
    let mut entries = Vec::new();
    for deployment in deployments.as_array().unwrap().iter().take(10) {
        let Some(id) = deployment["id"].as_u64().filter(|id| *id > 0) else {
            continue;
        };
        let Some(sha) = deployment["sha"].as_str().filter(|sha| {
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
        }) else {
            continue;
        };
        let status_path = format!("repos/{path}/deployments/{id}/statuses?per_page=20");
        let status = gh_json(root, &["api", "--method", "GET", &status_path])
            .ok()
            .and_then(|items| {
                items.as_array().and_then(|items| {
                    items
                        .iter()
                        .filter(|item| {
                            item["deployment_url"].as_str().is_some_and(|url| {
                                url.eq_ignore_ascii_case(&format!(
                                    "https://api.github.com/repos/{path}/deployments/{id}"
                                ))
                            })
                        })
                        .max_by_key(|item| {
                            (
                                item["created_at"].as_str().unwrap_or(""),
                                item["id"].as_u64().unwrap_or(0),
                            )
                        })
                        .cloned()
                })
            });
        entries.push(
            json!({"id":id,"sha":sha,"environment":deployment["environment"],
            "createdAt":deployment["created_at"],"status":status.as_ref().map(|s| &s["state"]),
            "statusUrl":status.as_ref().map(|s| &s["environment_url"])}),
        );
    }
    let releases = releases.as_array().unwrap().iter().take(10).map(|release| json!({
        "tag":release["tag_name"],"name":release["name"],"publishedAt":release["published_at"],
        "targetLabel":release["target_commitish"],"url":release["html_url"]
    })).collect::<Vec<_>>();
    Ok(json!({"repository":repository,"deployments":entries,"releases":releases}))
}

const REPO_CACHE_LIMIT: usize = 4 * 1024 * 1024;
const PAGE_SIZE: usize = 100;
pub fn github_accessible_repositories(root: &Path) -> Result<Value, String> {
    repository_page(root, None, |args| run("gh", root, args))
}

pub fn more_repositories(root: &Path, prior: &Value) -> Result<Value, String> {
    repository_page(root, Some(prior), |args| run("gh", root, args))
}

fn repository_page(
    root: &Path,
    prior: Option<&Value>,
    mut gh: impl FnMut(&[OsString]) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    let page = match prior {
        None => 1,
        Some(snapshot) => {
            let page = snapshot["nextPage"]
                .as_u64()
                .filter(|n| (2..=101).contains(n))
                .ok_or("Refresh repositories before loading another page")?;
            if snapshot["repositories"].as_array().map(Vec::len)
                != Some((page as usize - 1) * PAGE_SIZE)
            {
                return Err("Incomplete page history. Refresh repositories.".into());
            }
            page
        }
    };
    let user_bytes = gh(&["api".into(), "user".into()])?;
    let user: Value =
        serde_json::from_slice(&user_bytes).map_err(|_| "GitHub account response invalid")?;
    let account = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub account unavailable")?;
    let endpoint = "user/repos?per_page=100&affiliation=owner,collaborator,organization_member";
    if let Some(old) = prior
        && (old["account"] != account
            || old["accountId"].as_u64().unwrap_or(0) == 0
            || old["accountId"] != user["id"])
    {
        return Err("Account changed. Refresh repositories.".into());
    }
    let endpoint = if page == 1 {
        endpoint.to_owned()
    } else {
        format!("{endpoint}&page={page}")
    };
    let repo_bytes = gh(&[
        "api".into(),
        "--method".into(),
        "GET".into(),
        endpoint.into(),
        "--jq".into(),
        "[.[] | {id, full_name, private, archived, fork, updated_at}]".into(),
    ])?;
    let repos: Value =
        serde_json::from_slice(&repo_bytes).map_err(|_| "GitHub repository response invalid")?;
    let repos = repos.as_array().ok_or("GitHub repositories unavailable")?;
    let confirmed_user: Value = serde_json::from_slice(&gh(&["api".into(), "user".into()])?)
        .map_err(|_| "Invalid account after repository refresh")?;
    if confirmed_user["login"].as_str() != Some(account) || confirmed_user["id"] != user["id"] {
        return Err("Account changed during repository refresh".into());
    }
    let local = selected_github_repo(root).ok();
    let entries = repos
        .iter()
        .take(PAGE_SIZE)
        .filter_map(|item| {
            let full = item["full_name"].as_str()?;
            let slug = format!("github.com/{full}");
            if github_slug(&format!("https://{slug}")).is_err() {
                return None;
            }
            Some(
                json!({"id":item["id"].as_u64(),"repository":slug,"private":item["private"],"updatedAt":item["updated_at"],
            "archived":item["archived"].as_bool(),"fork":item["fork"].as_bool(),
            "localOrigin":local.as_ref().is_some_and(|origin| origin.eq_ignore_ascii_case(&slug))}),
            )
        })
        .collect::<Vec<_>>();
    let mut all = prior
        .and_then(|s| s["repositories"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    if entries.len() != repos.len()
        || all.iter().chain(&entries).any(|r| {
            r["id"]
                .as_u64()
                .is_none_or(|id| id == 0 || !seen.insert(id))
        })
    {
        return Err("Invalid or overlapping page. Refresh repositories.".into());
    }
    if let Some(old) = prior
        && old["localOrigin"].as_str() != local.as_deref()
    {
        return Err("Local origin changed. Refresh repositories.".into());
    }
    let full = entries.len() == PAGE_SIZE;
    if page > 100 && !entries.is_empty() {
        return Err("Repository list exceeds 10,000 rows".into());
    }
    all.extend(entries);
    let next = full.then_some(page + 1);
    let confirmed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    Ok(
        json!({"account":account,"accountId":user["id"].as_u64(),"confirmedAt":confirmed,"localOrigin":local,"repositories":all,"nextPage":next}),
    )
}

/// Compare only unambiguous GitHub identities. A missing row may reflect pagination.
pub fn repository_renames(previous: &Value, current: &Value) -> Vec<(String, String)> {
    fn identities(snapshot: &Value) -> std::collections::BTreeMap<u64, Option<&str>> {
        let mut result = std::collections::BTreeMap::new();
        for row in snapshot["repositories"]
            .as_array()
            .into_iter()
            .flatten()
            .take(10000)
        {
            let Some(id) = row["id"].as_u64().filter(|n| *n > 0) else {
                continue;
            };
            let name = row["repository"]
                .as_str()
                .filter(|name| github_slug(&format!("https://{name}")).as_deref() == Ok(*name));
            result
                .entry(id)
                .and_modify(|old| *old = None)
                .or_insert(name);
        }
        result
    }
    if previous["accountId"].as_u64().unwrap_or_default() == 0
        || previous["accountId"] != current["accountId"]
        || previous["account"] != current["account"]
        || previous["confirmedAt"].as_u64().unwrap_or(u64::MAX)
            > current["confirmedAt"].as_u64().unwrap_or_default()
    {
        return Vec::new();
    }
    let before = identities(previous);
    identities(current)
        .into_iter()
        .filter_map(|(id, name)| {
            let from = before.get(&id).copied().flatten()?;
            let to = name?;
            (from != to).then(|| (from.to_owned(), to.to_owned()))
        })
        .collect()
}

pub fn save_repository_cache(path: &Path, snapshot: &Value) -> Result<(), String> {
    if snapshot["account"].as_str().is_none()
        || snapshot["confirmedAt"].as_u64().is_none()
        || snapshot["repositories"].as_array().is_none()
    {
        return Err("Repository snapshot invalid".into());
    }
    let bytes = serde_json::to_vec(snapshot).map_err(|e| e.to_string())?;
    if bytes.len() > REPO_CACHE_LIMIT {
        return Err("Repository snapshot exceeds 4 MiB".into());
    }
    let parent = path.parent().ok_or("Cache directory unavailable")?;
    if parent
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err("Cache directory is a link".into());
    }
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let temp = path.with_extension(format!("{}-{stamp}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    })()
    .map_err(|e: std::io::Error| e.to_string());
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

pub fn load_repository_cache(path: &Path) -> Result<Value, String> {
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > REPO_CACHE_LIMIT as u64 {
        return Err("Repository cache is not a small regular file".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "Repository cache invalid")?;
    if value["account"].as_str().is_none()
        || value["confirmedAt"].as_u64().is_none()
        || value["repositories"].as_array().is_none()
    {
        return Err("Repository cache invalid".into());
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OriginChange {
    Connect(String),
    Change(String),
    Disconnect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginReview {
    pub change: OriginChange,
    pub current: Option<String>,
    before: Vec<u8>,
}

type OriginConfig = (Vec<u8>, Vec<String>, Vec<String>);
fn origin_config(root: &Path) -> Result<OriginConfig, String> {
    if !root.join(".git").exists() {
        return Err("Select a Git repository root".into());
    }
    let bytes = run(
        "git",
        root,
        &[
            "config".into(),
            "--local".into(),
            "--null".into(),
            "--list".into(),
        ],
    )?;
    if bytes.len() as u64 >= LIMIT {
        return Err("Git configuration exceeds inspection limit".into());
    }
    let mut selected = Vec::new();
    let mut urls = Vec::new();
    let mut push_urls = Vec::new();
    for entry in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let Some(index) = entry.iter().position(|b| *b == b'\n') else {
            continue;
        };
        let (key, value) = entry.split_at(index);
        let value = &value[1..];
        if key.starts_with(b"remote.origin.") {
            selected.extend_from_slice(entry);
            selected.push(0);
            if key == b"remote.origin.url" {
                urls.push(
                    String::from_utf8(value.to_vec()).map_err(|_| "Origin URL is not UTF-8")?,
                );
            }
            if key == b"remote.origin.pushurl" {
                push_urls.push(
                    String::from_utf8(value.to_vec())
                        .map_err(|_| "Origin push URL is not UTF-8")?,
                );
            }
        }
    }
    Ok((selected, urls, push_urls))
}

fn origin_url(root: &Path) -> Result<String, String> {
    let (_, urls, _) = origin_config(root)?;
    if urls.len() != 1 {
        return Err("Origin is disconnected or has multiple URLs".into());
    }
    Ok(urls.into_iter().next().unwrap())
}

pub fn review_origin(root: &Path, change: OriginChange) -> Result<OriginReview, String> {
    let (before, urls, push_urls) = origin_config(root)?;
    if urls.len() > 1 || push_urls.len() > 1 {
        return Err("Multiple origin URLs require Git CLI review".into());
    }
    let current = urls.first().cloned();
    if let Some(url) = &current {
        github_slug(url)?;
    }
    if let Some(url) = push_urls.first() {
        github_slug(url)?;
    }
    match &change {
        OriginChange::Connect(url) if current.is_none() && push_urls.is_empty() => {
            github_slug(url)?;
        }
        OriginChange::Change(url) if current.is_some() && push_urls.is_empty() => {
            github_slug(url)?;
        }
        OriginChange::Disconnect if current.is_some() && push_urls.is_empty() => {}
        _ => return Err("Origin state changed or custom push URL needs separate review".into()),
    }
    Ok(OriginReview {
        change,
        current,
        before,
    })
}

pub fn apply_origin(root: &Path, expected: &OriginReview) -> Result<(), String> {
    if review_origin(root, expected.change.clone())? != *expected {
        return Err("Origin settings changed. Review again".into());
    }
    match &expected.change {
        OriginChange::Connect(url) => {
            if !expected
                .before
                .split(|b| *b == 0)
                .any(|entry| entry.starts_with(b"remote.origin.fetch\n"))
            {
                git(
                    root,
                    &[
                        "config",
                        "--local",
                        "--add",
                        "remote.origin.fetch",
                        "+refs/heads/*:refs/remotes/origin/*",
                    ],
                )?;
            }
            git(
                root,
                &["config", "--local", "--add", "remote.origin.url", url],
            )?;
        }
        OriginChange::Change(url) => {
            git(
                root,
                &[
                    "config",
                    "--local",
                    "--replace-all",
                    "remote.origin.url",
                    url,
                ],
            )?;
        }
        OriginChange::Disconnect => {
            git(
                root,
                &["config", "--local", "--unset-all", "remote.origin.url"],
            )?;
        }
    }
    Ok(())
}

pub fn github_fork_relationship(root: &Path) -> Result<Value, String> {
    let repository = selected_github_repo(root)?;
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let bytes = run("gh", root, &["api".into(), format!("repos/{path}").into()])?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "GitHub repository response invalid")?;
    let actual = value["full_name"]
        .as_str()
        .ok_or("Repository identity unavailable")?;
    if !format!("github.com/{actual}").eq_ignore_ascii_case(&repository) {
        return Err("Repository identity mismatch".into());
    }
    Ok(json!({"repository":repository,"fork":value["fork"],
        "parent":value["parent"]["full_name"],"source":value["source"]["full_name"]}))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueEditReview {
    pub repository: String,
    pub account: String,
    pub number: u64,
    pub title: String,
    pub current: Value,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub milestone: Option<u64>,
    pub clear: [bool; 3],
}

pub fn review_issue_edit(
    root: &Path,
    number: u64,
    labels: Vec<String>,
    assignee: Option<String>,
    milestone: Option<u64>,
    clear: [bool; 3],
) -> Result<IssueEditReview, String> {
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    if (clear[0] && !labels.is_empty())
        || (clear[1] && assignee.is_some())
        || (clear[2] && milestone.is_some())
    {
        return Err("Choose clear or a replacement value for each field".into());
    }
    if number == 0
        || (labels.is_empty()
            && assignee.is_none()
            && milestone.is_none()
            && !clear.iter().any(|v| *v))
        || labels.len() > 30
        || labels.iter().any(|label| {
            label.is_empty() || label.len() > 100 || label.chars().any(char::is_control)
        })
        || assignee.as_ref().is_some_and(|name| {
            name.is_empty()
                || name.len() > 39
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || milestone == Some(0)
    {
        return Err("Invalid issue label, assignee or milestone".into());
    }
    let mut unique = std::collections::BTreeSet::new();
    if !labels
        .iter()
        .all(|label| unique.insert(label.to_lowercase()))
    {
        return Err("Duplicate labels".into());
    }
    let repository = selected_github_repo(root)?;
    let account_bytes = run("gh", root, &["api".into(), "user".into()])?;
    let user: Value =
        serde_json::from_slice(&account_bytes).map_err(|_| "GitHub account response invalid")?;
    let account = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub account unavailable")?
        .to_owned();
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let response = run(
        "gh",
        root,
        &["api".into(), format!("repos/{path}/issues/{number}").into()],
    )?;
    let issue: Value = serde_json::from_slice(&response).map_err(|_| "Issue response invalid")?;
    if issue["number"].as_u64() != Some(number)
        || issue["state"].as_str() != Some("open")
        || issue.get("pull_request").is_some()
    {
        return Err("Select an open issue in this repository".into());
    }
    let title = issue["title"]
        .as_str()
        .ok_or("Issue title unavailable")?
        .to_owned();
    let current = json!({"updatedAt":issue["updated_at"], "labels":issue["labels"], "assignees":issue["assignees"], "milestone":issue["milestone"]});
    Ok(IssueEditReview {
        repository,
        account,
        number,
        title,
        current,
        labels,
        assignee,
        milestone,
        clear,
    })
}

pub fn apply_issue_edit(root: &Path, expected: &IssueEditReview) -> Result<(), String> {
    crate::policy::check(root, crate::policy::Action::Transfer).map_err(|e| e.to_string())?;
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    if review_issue_edit(
        root,
        expected.number,
        expected.labels.clone(),
        expected.assignee.clone(),
        expected.milestone,
        expected.clear,
    )? != *expected
    {
        return Err("Issue, account or repository changed. Review again".into());
    }
    let path = expected
        .repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let mut fields = serde_json::Map::new();
    if !expected.labels.is_empty() || expected.clear[0] {
        fields.insert("labels".into(), json!(expected.labels));
    }
    if let Some(assignee) = &expected.assignee {
        fields.insert("assignees".into(), json!([assignee]));
    } else if expected.clear[1] {
        fields.insert("assignees".into(), json!([]));
    }
    if let Some(milestone) = expected.milestone {
        fields.insert("milestone".into(), json!(milestone));
    } else if expected.clear[2] {
        fields.insert("milestone".into(), Value::Null);
    }
    let body = Value::Object(fields);
    let bytes = serde_json::to_vec(&body).map_err(|_| "Issue edit could not be encoded")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let temp = std::env::temp_dir().join(format!(
        "kitweft-issue-edit-{}-{stamp}.json",
        std::process::id()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|_| "Could not prepare issue edit")?;
    use std::io::Write;
    let result = (|| {
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "Could not write issue edit")?;
        let args: Vec<OsString> = vec![
            "api".into(),
            "--method".into(),
            "PATCH".into(),
            format!("repos/{path}/issues/{}", expected.number).into(),
            "--input".into(),
            temp.as_os_str().into(),
        ];
        let response = run("gh", root, &args)
            .map_err(|_| "GitHub issue edit failed. Refresh the issue before retrying")?;
        let value: Value = serde_json::from_slice(&response)
            .map_err(|_| "GitHub edit response invalid. Refresh issue before retrying")?;
        if value["number"].as_u64() != Some(expected.number) {
            return Err("GitHub did not confirm issue edit".into());
        }
        if !expected.labels.is_empty() || expected.clear[0] {
            let actual = value["labels"]
                .as_array()
                .ok_or("Issue edit confirmation incomplete. Refresh issue")?;
            let expected_names = expected
                .labels
                .iter()
                .map(|s| s.to_lowercase())
                .collect::<std::collections::BTreeSet<_>>();
            let actual_names = actual
                .iter()
                .filter_map(|v| v["name"].as_str())
                .map(str::to_lowercase)
                .collect::<std::collections::BTreeSet<_>>();
            if actual_names != expected_names {
                return Err("Issue labels differed after edit. Refresh issue".into());
            }
        }
        if let Some(assignee) = &expected.assignee {
            let actual = value["assignees"]
                .as_array()
                .ok_or("Issue edit confirmation incomplete. Refresh issue")?;
            if actual.len() != 1
                || actual[0]["login"]
                    .as_str()
                    .is_none_or(|name| !name.eq_ignore_ascii_case(assignee))
            {
                return Err("Issue assignee differed after edit. Refresh issue".into());
            }
        }
        if expected.clear[1]
            && value["assignees"]
                .as_array()
                .is_none_or(|items| !items.is_empty())
        {
            return Err("Issue assignees differed after edit. Refresh issue".into());
        }
        if let Some(milestone) = expected.milestone
            && value["milestone"]["number"].as_u64() != Some(milestone)
        {
            return Err("Issue milestone differed after edit. Refresh issue".into());
        }
        if expected.clear[2] && !value["milestone"].is_null() {
            return Err("Issue milestone differed after edit. Refresh issue".into());
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(temp);
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSwitchReview {
    pub repository: String,
    pub current: String,
    pub target: String,
    pub accounts: Vec<String>,
}

fn gh_accounts(root: &Path) -> Result<Vec<(String, bool)>, String> {
    let args: Vec<OsString> = vec![
        "auth".into(),
        "status".into(),
        "--hostname".into(),
        "github.com".into(),
        "--no-refresh".into(),
        "--json".into(),
        "hosts".into(),
        "--jq".into(),
        "[.hosts[\"github.com\"][] | {login,active}]".into(),
    ];
    let bytes = run("gh", root, &args).map_err(|_| "GitHub CLI account status unavailable")?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "GitHub CLI account status invalid")?;
    let accounts = value
        .as_array()
        .ok_or("GitHub CLI accounts unavailable")?
        .iter()
        .map(|item| {
            let login = item["login"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("GitHub account login invalid")?;
            let active = item["active"]
                .as_bool()
                .ok_or("GitHub account status invalid")?;
            Ok((login.to_owned(), active))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if accounts.iter().filter(|(_, active)| *active).count() != 1 {
        return Err("One active GitHub account is required".into());
    }
    Ok(accounts)
}

pub fn review_account_switch(root: &Path, target: &str) -> Result<AccountSwitchReview, String> {
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    if target.is_empty()
        || target.len() > 100
        || !target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Select one GitHub login".into());
    }
    let repository = selected_github_repo(root)?;
    let accounts = gh_accounts(root)?;
    let current = accounts
        .iter()
        .find(|(_, active)| *active)
        .ok_or("Active account unavailable")?
        .0
        .clone();
    if current.eq_ignore_ascii_case(target) {
        return Err("Target account is already active".into());
    }
    let selected = accounts
        .iter()
        .find(|(login, _)| login.eq_ignore_ascii_case(target))
        .ok_or("Target account is not in GitHub CLI")?
        .0
        .clone();
    Ok(AccountSwitchReview {
        repository,
        current,
        target: selected,
        accounts: accounts.into_iter().map(|(login, _)| login).collect(),
    })
}

pub fn switch_account_reviewed(root: &Path, expected: &AccountSwitchReview) -> Result<(), String> {
    crate::policy::check(root, crate::policy::Action::RemoteWrite).map_err(|e| e.to_string())?;
    if review_account_switch(root, &expected.target)? != *expected {
        return Err("Account or repository changed. Review again".into());
    }
    let args: Vec<OsString> = vec![
        "auth".into(),
        "switch".into(),
        "--hostname".into(),
        "github.com".into(),
        "--user".into(),
        expected.target.clone().into(),
    ];
    run("gh", root, &args)
        .map_err(|_| "GitHub CLI account switch failed. Check current account before retrying")?;
    let accounts = gh_accounts(root)?;
    if !accounts
        .iter()
        .any(|(login, active)| *active && login.eq_ignore_ascii_case(&expected.target))
    {
        return Err("GitHub CLI did not confirm target account. Refresh account status".into());
    }
    Ok(())
}

fn tracking_state(status: &str) -> Option<Value> {
    // The command runner bounds output. A partial final record cannot prove totals.
    if status.len() as u64 >= LIMIT || !status.ends_with('\0') {
        return None;
    }
    let mut branch = None;
    let mut upstream = None;
    let mut ahead = None;
    let mut behind = None;
    let (mut changed, mut conflicts) = (0usize, 0usize);
    for row in status.split_terminator('\0') {
        if let Some(name) = row.strip_prefix("# branch.head ") {
            branch = Some(name);
        } else if let Some(name) = row.strip_prefix("# branch.upstream ") {
            upstream = Some(name);
        } else if let Some(counts) = row.strip_prefix("# branch.ab +") {
            let (a, b) = counts.split_once(" -")?;
            ahead = a.parse::<u64>().ok();
            behind = b.parse::<u64>().ok();
        } else if row.starts_with("u ") {
            changed += 1;
            conflicts += 1;
        } else if row.starts_with("1 ") || row.starts_with("? ") {
            changed += 1;
        } else if !row.starts_with("# ") {
            return None;
        }
    }
    Some(
        json!({"branch":branch?,"upstream":upstream,"ahead":ahead,"behind":behind,"changed":changed,"conflicts":conflicts}),
    )
}

pub fn compare_local_clones(
    root: &Path,
    paths: &[PathBuf],
    snapshot: &Value,
    offline: bool,
) -> Result<Value, String> {
    let account = snapshot["account"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Repository snapshot account unavailable")?;
    let listed = snapshot["repositories"]
        .as_array()
        .ok_or("Repository snapshot invalid")?;
    if paths.is_empty() || paths.len() > 20 {
        return Err("Choose 1 to 20 local repository roots".into());
    }
    let stored_origin = snapshot["localOrigin"].as_str();
    let current_origin = selected_github_repo(root).ok();
    let origin_changed = stored_origin != current_origin.as_deref();
    let mut groups = std::collections::BTreeMap::<PathBuf, usize>::new();
    let mut entries = Vec::new();
    for entered in paths {
        if !entered.is_absolute() {
            return Err("Choose absolute local repository roots".into());
        }
        let folder = entered
            .canonicalize()
            .map_err(|_| "Selected local path unavailable")?;
        if !folder.is_dir()
            || folder.join(".git").symlink_metadata().is_err()
            || folder.join(".git").is_symlink()
        {
            return Err("Choose a Git repository root without linked .git symlinks".into());
        }
        let top = git(&folder, &["rev-parse", "--show-toplevel"])?;
        if Path::new(&top).canonicalize().ok().as_deref() != Some(folder.as_path()) {
            return Err("Choose repository root, not a nested folder".into());
        }
        let common = git(&folder, &["rev-parse", "--git-common-dir"])?;
        let common = folder
            .join(common)
            .canonicalize()
            .map_err(|_| "Git common directory unavailable")?;
        let next = groups.len() + 1;
        let group = *groups.entry(common).or_insert(next);
        let remote = git(&folder, &["remote", "get-url", "origin"])
            .ok()
            .and_then(|url| github_slug(&url).ok());
        let matched = remote.as_ref().and_then(|slug| {
            listed.iter().find(|item| {
                item["repository"]
                    .as_str()
                    .is_some_and(|known| known.eq_ignore_ascii_case(slug))
            })
        });
        let local_only = if remote.is_some() {
            Some(false)
        } else {
            git(&folder, &["remote"]).ok().map(|names| names.is_empty())
        };
        let status = git(
            &folder,
            &[
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v2",
                "--branch",
                "--ahead-behind",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=none",
                "-z",
            ],
        )
        .ok()
        .and_then(|s| tracking_state(&s));
        entries.push(json!({"path":folder,"repository":remote,"cloneGroup":group,"localOnly":local_only,
            "linkedWorktree":folder.join(".git").is_file(),"listedForSnapshotAccount":matched.is_some(),
            "archived":matched.and_then(|row|row["archived"].as_bool()),
            "fork":matched.and_then(|row|row["fork"].as_bool()),"status":status}));
    }
    Ok(
        json!({"account":account,"confirmedAt":snapshot["confirmedAt"],"offline":offline,
        "storedOrigin":stored_origin,"currentOrigin":current_origin,"originChanged":origin_changed,"clones":entries}),
    )
}

pub fn save_clone_destination(
    file: &Path,
    account: &str,
    parent: &Path,
) -> Result<PathBuf, String> {
    if account.is_empty()
        || account.len() > 100
        || !account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Choose one account login".into());
    }
    if !parent.is_absolute() {
        return Err("Clone parent must be an absolute directory".into());
    }
    let parent = parent
        .canonicalize()
        .map_err(|_| "Clone parent unavailable")?;
    if !parent.is_dir() {
        return Err("Clone parent must be an existing directory".into());
    }
    crate::catalog::update_file(file, |data| {
        let map = data
            .as_object_mut()
            .ok_or_else(|| io::Error::other("Clone preferences invalid"))?;
        map.insert(account.to_owned(), json!(parent));
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok(parent)
}

pub fn clone_destination(file: &Path, account: &str) -> Result<Option<PathBuf>, String> {
    if account.is_empty() {
        return Err("Choose account login".into());
    }
    let data = crate::catalog::details(file).map_err(|e| e.to_string())?;
    let path = data[account].as_str().map(PathBuf::from);
    Ok(path.filter(|path| path.is_absolute()))
}

/// Owner-level Projects and repository security summaries, never secret values.
pub fn github_projects_security(root: &Path) -> Result<Value, String> {
    fn category(error: &str) -> &'static str {
        if error.contains("timed out") {
            "Timed out"
        } else if error.contains("404") {
            "Not configured or unavailable (404)"
        } else if error.contains("401") || error.contains("403") {
            "Access denied"
        } else {
            "Unavailable"
        }
    }
    let repository = selected_github_repo(root)?;
    let account_before = run("gh", root, &["api".into(), "user".into()])?;
    let user: Value =
        serde_json::from_slice(&account_before).map_err(|_| "GitHub account response invalid")?;
    let account = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub account unavailable")?;
    let path = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let owner = path.split('/').next().ok_or("Invalid repository owner")?;
    let project_args: Vec<OsString> = vec![
        "project".into(),
        "list".into(),
        "--owner".into(),
        owner.into(),
        "--format".into(),
        "json".into(),
        "--limit".into(),
        "21".into(),
        "--jq".into(),
        "{projects:[.projects[] | {number,title,url,closed}]}".into(),
    ];
    let project_result = run("gh", root, &project_args)
        .map_err(|e| category(&e).to_owned())
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|_| "Unexpected Projects response".into())
        })
        .and_then(|value| {
            value["projects"]
                .as_array()
                .cloned()
                .ok_or("Unexpected Projects response".into())
        });
    let (projects, projects_truncated, project_error) = match project_result {
        Ok(items) => (items.iter().take(20).map(|item| json!({"number":item["number"],"title":item["title"],"closed":item["closed"]})).collect(), items.len() > 20, Value::Null),
        Err(error) => (Vec::new(), false, json!(error)),
    };
    let query = |kind: &str, projection: &str| {
        let args: Vec<OsString> = vec![
            "api".into(),
            "--method".into(),
            "GET".into(),
            format!("repos/{path}/{kind}/alerts?state=open&per_page=21").into(),
            "--jq".into(),
            projection.into(),
        ];
        let result = run("gh", root, &args)
            .map_err(|e| category(&e).to_owned())
            .and_then(|bytes| {
                serde_json::from_slice::<Value>(&bytes)
                    .map_err(|_| "Unexpected alerts response".into())
            })
            .and_then(|value| {
                value
                    .as_array()
                    .cloned()
                    .ok_or("Unexpected alerts response".into())
            });
        match result {
            Ok(items) => (items.iter().take(20).map(|item| json!({"number":item["number"],"state":item["state"],"title":item["title"],"severity":item["severity"]})).collect(), items.len() > 20, Value::Null),
            Err(error) => (Vec::new(), false, json!(error)),
        }
    };
    let (dependabot, dependabot_truncated, dependabot_error) = query(
        "dependabot",
        "[.[] | {number,state,url: .html_url,title: .security_advisory.summary,severity: .security_vulnerability.severity}]",
    );
    let (code_scanning, code_scanning_truncated, code_scanning_error) = query(
        "code-scanning",
        "[.[] | {number,state,url: .html_url,title: .rule.id,severity: (.rule.security_severity_level // .rule.severity)}]",
    );
    let (secret_scanning, secret_scanning_truncated, secret_scanning_error) = query(
        "secret-scanning",
        "[.[] | {number,state,url: .html_url,title: .secret_type_display_name}]",
    );
    let account_after = run("gh", root, &["api".into(), "user".into()])?;
    let after: Value =
        serde_json::from_slice(&account_after).map_err(|_| "GitHub account response invalid")?;
    if after["login"].as_str() != Some(account) || selected_github_repo(root)? != repository {
        return Err("GitHub account or repository changed during refresh".into());
    }
    Ok(
        json!({"repository":repository,"account":account,"projectOwner":owner,"projects":projects,"projectsTruncated":projects_truncated,"projectsError":project_error,
        "dependabot":dependabot,"dependabotTruncated":dependabot_truncated,"dependabotError":dependabot_error,"codeScanning":code_scanning,"codeScanningTruncated":code_scanning_truncated,"codeScanningError":code_scanning_error,
        "secretScanning":secret_scanning,"secretScanningTruncated":secret_scanning_truncated,"secretScanningError":secret_scanning_error}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn tracking_reports_conflicts_without_leaking_paths_or_truncated_totals() {
        let state=tracking_state("# branch.head topic\0# branch.upstream origin/topic\0# branch.ab +0 -2\0u UU file\0? other\0").unwrap();
        assert_eq!(state["conflicts"], 1);
        assert_eq!(state["changed"], 2);
        assert_eq!(state["behind"], 2);
        assert!(tracking_state("# branch.head topic\0? incomplete").is_none());
        assert!(
            tracking_state(&format!(
                "# branch.head topic\0? {}\0",
                "a".repeat(LIMIT as usize)
            ))
            .is_none()
        );
    }

    #[test]
    fn clone_comparison_keeps_separate_clones_worktrees_and_account_preferences() {
        let scope = std::env::temp_dir().join(format!(
            "kitweft-links-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&scope).unwrap();
        let first = scope.join("first");
        let second = scope.join("second");
        let worktree = scope.join("linked");
        for root in [&first, &second] {
            std::fs::create_dir(root).unwrap();
            local(root, &["init", "-q"]);
            local(
                root,
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://github.com/club/code.git",
                ],
            );
        }
        local(&first, &["config", "user.name", "Test"]);
        local(&first, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(first.join("a"), "one").unwrap();
        local(&first, &["add", "a"]);
        local(&first, &["commit", "-qm", "base"]);
        local(
            &first,
            &[
                "worktree",
                "add",
                "-qb",
                "topic",
                worktree.to_str().unwrap(),
            ],
        );
        let mut snapshot = json!({"account":"alice","confirmedAt":123,"localOrigin":"github.com/club/code","repositories":[{"repository":"github.com/club/code","archived":true,"fork":false}]});
        local(&first, &["branch", "tracking"]);
        local(&first, &["branch", "--set-upstream-to=tracking"]);
        local(&first, &["commit", "--allow-empty", "-qm", "ahead"]);
        std::fs::write(worktree.join("untracked-private-name"), "unused").unwrap();
        assert!(compare_local_clones(&first, &[PathBuf::from("first")], &snapshot, false).is_err());
        assert!(
            save_clone_destination(&scope.join("prefs.json"), "alice", Path::new(".")).is_err()
        );
        let found = compare_local_clones(
            &first,
            &[first.clone(), second.clone(), worktree.clone()],
            &snapshot,
            false,
        )
        .unwrap();
        assert_eq!(
            found["clones"][0]["cloneGroup"],
            found["clones"][2]["cloneGroup"]
        );
        assert_ne!(
            found["clones"][0]["cloneGroup"],
            found["clones"][1]["cloneGroup"]
        );
        assert_eq!(found["clones"][2]["linkedWorktree"], true);
        assert_eq!(found["clones"][0]["status"]["ahead"], 1);
        assert_eq!(found["clones"][0]["status"]["behind"], 0);
        assert_eq!(found["clones"][0]["archived"], true);
        assert_eq!(found["clones"][0]["fork"], false);
        assert!(found["clones"][1]["status"]["ahead"].is_null());
        assert_eq!(found["clones"][2]["status"]["changed"], 1);
        assert!(!found.to_string().contains("untracked-private-name"));
        std::fs::remove_file(worktree.join("untracked-private-name")).unwrap();
        local(
            &first,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/club/renamed.git",
            ],
        );
        let offline =
            compare_local_clones(&first, std::slice::from_ref(&second), &snapshot, true).unwrap();
        assert_eq!(offline["originChanged"], true);
        assert_eq!(offline["clones"][0]["listedForSnapshotAccount"], true);
        snapshot["repositories"][0]["repository"] = json!("github.com/club/renamed");
        let renamed =
            compare_local_clones(&first, std::slice::from_ref(&second), &snapshot, true).unwrap();
        assert_eq!(renamed["clones"][0]["listedForSnapshotAccount"], false);
        let settings = scope.join("prefs.json");
        save_clone_destination(&settings, "alice", &first).unwrap();
        save_clone_destination(&settings, "bob", &second).unwrap();
        assert_eq!(
            clone_destination(&settings, "alice").unwrap(),
            Some(first.canonicalize().unwrap())
        );
        assert_eq!(
            clone_destination(&settings, "bob").unwrap(),
            Some(second.canonicalize().unwrap())
        );
        assert_eq!(clone_destination(&settings, "carol").unwrap(), None);
        local(&first, &["worktree", "remove", worktree.to_str().unwrap()]);
        std::fs::remove_dir_all(scope).unwrap();
    }

    #[test]
    fn origin_changes_preserve_other_git_settings_and_local_work() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-origin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        local(&root, &["init", "-q"]);
        fs::write(root.join("draft"), "keep").unwrap();
        let connect = review_origin(
            &root,
            OriginChange::Connect("https://github.com/a/b.git".into()),
        )
        .unwrap();
        apply_origin(&root, &connect).unwrap();
        assert_eq!(
            local(
                &root,
                &["config", "--local", "--get", "remote.origin.fetch"]
            ),
            "+refs/heads/*:refs/remotes/origin/*"
        );
        assert!(apply_origin(&root, &connect).is_err());
        let change =
            review_origin(&root, OriginChange::Change("git@github.com:a/c.git".into())).unwrap();
        local(
            &root,
            &["config", "--local", "remote.origin.tagopt", "--no-tags"],
        );
        assert!(apply_origin(&root, &change).is_err());
        let change =
            review_origin(&root, OriginChange::Change("git@github.com:a/c.git".into())).unwrap();
        apply_origin(&root, &change).unwrap();
        let disconnect = review_origin(&root, OriginChange::Disconnect).unwrap();
        apply_origin(&root, &disconnect).unwrap();
        assert!(
            selected_github_repo(&root)
                .unwrap_err()
                .contains("disconnected")
        );
        assert!(fetch(&root).unwrap_err().contains("disconnected"));
        assert!(pull_ff(&root).unwrap_err().contains("disconnected"));
        assert_eq!(
            local(
                &root,
                &["config", "--local", "--get", "remote.origin.fetch"]
            ),
            "+refs/heads/*:refs/remotes/origin/*"
        );
        assert_eq!(fs::read_to_string(root.join("draft")).unwrap(), "keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn additional_repository_page_is_account_bound_and_non_destructive() {
        let root = std::env::temp_dir().join(format!("kw-pages-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let rows = (1..=100)
            .map(|id| json!({"id":id,"full_name":format!("team/p{id}"),"archived":id==1,"fork":id==2}))
            .collect::<Vec<_>>();
        let user = json!({"login":"demo","id":123});
        let first = repository_page(&root, None, |args| {
            Ok(if args[1] == "user" {
                user.clone()
            } else {
                let fields = args.last().unwrap().to_string_lossy();
                assert!(fields.contains("archived") && fields.contains("fork"));
                json!(rows)
            }
            .to_string()
            .into_bytes())
        })
        .unwrap();
        assert_eq!(first["nextPage"], 2);
        let page = |id| {
            repository_page(&root, Some(&first), |args| {
                if args[1] == "user" {
                    return Ok(user.to_string().into_bytes());
                }
                assert!(args[3].to_string_lossy().ends_with("&page=2"));
                Ok(json!([{"id":id,"full_name":"team/last"}])
                    .to_string()
                    .into_bytes())
            })
        };
        assert!(page(1).is_err());
        assert!(
            repository_page(&root, Some(&first), |_| Ok(
                br#"{"login":"demo","id":456}"#.to_vec()
            ))
            .is_err()
        );
        let second = page(101).unwrap();
        assert_eq!(first["repositories"].as_array().unwrap().len(), 100);
        assert_eq!(second["repositories"].as_array().unwrap().len(), 101);
        assert!(second["nextPage"].is_null());
        let file = root.join("cache.json");
        save_repository_cache(&file, &second).unwrap();
        let cached = load_repository_cache(&file).unwrap();
        assert_eq!(cached["repositories"][0]["archived"], true);
        assert_eq!(cached["repositories"][1]["fork"], true);
        assert!(cached["repositories"][100]["archived"].is_null());
        let mut renamed = second.clone();
        renamed["repositories"][100]["repository"] = json!("github.com/team/moved");
        assert_eq!(repository_renames(&cached, &renamed).len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repository_id_survives_rename_but_not_reuse_or_account_changes() {
        let old = json!({"account":"alice","accountId":1,"confirmedAt":5,"repositories":[{"repository":"github.com/team/old","id":42}]});
        let mut new = old.clone();
        new["confirmedAt"] = json!(6);
        new["repositories"][0]["repository"] = json!("github.com/team/new");
        assert_eq!(
            repository_renames(&old, &new),
            vec![("github.com/team/old".into(), "github.com/team/new".into())]
        );
        assert!(repository_renames(&new, &old).is_empty());
        for key in ["id", "accountId"] {
            let mut changed = new.clone();
            if key == "id" {
                changed["repositories"][0][key] = json!(99);
            } else {
                changed[key] = json!(99);
            }
            assert!(repository_renames(&old, &changed).is_empty());
        }
        let mut legacy = old.clone();
        legacy["accountId"] = Value::Null;
        assert!(repository_renames(&legacy, &new).is_empty());
        new["repositories"]
            .as_array_mut()
            .unwrap()
            .push(old["repositories"][0].clone());
        assert!(repository_renames(&old, &new).is_empty());
        new["repositories"] = json!([]);
        assert!(repository_renames(&old, &new).is_empty());
    }

    #[test]
    fn account_overview_uses_mocked_api_values_without_auth_side_effects() {
        let user = json!({"login":"alice"});
        let orgs = json!([{"login":"club"}]);
        let own = account_overview("github.com/alice/code", &user, &orgs).unwrap();
        assert_eq!(own["ownerMatchesAccount"], true);
        let organization = account_overview("github.com/club/code", &user, &orgs).unwrap();
        assert_eq!(organization["ownerMatchesOrganization"], true);
        let other = account_overview("github.com/bob/code", &user, &orgs).unwrap();
        assert_eq!(other["ownerMatchesAccount"], false);
        assert_eq!(other["ownerMatchesOrganization"], false);
        assert!(account_overview("github.com/x/y", &json!({}), &orgs).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn account_overview_calls_only_mocked_gh() {
        use std::os::unix::fs::PermissionsExt;
        const FLAG: &str = "KITWEFT_ACCOUNT_TEST_ROOT";
        if let Some(path) = std::env::var_os(FLAG) {
            let root = Path::new(&path);
            let report = overlap::review(root, [11, 12]).unwrap();
            assert!(
                report.contains("#11 (base bbbbbbbb → aaaaaaaa)") && report.ends_with("common.rs")
            );
            let value = github_account_overview(root).unwrap();
            assert_eq!(value["login"], "alice");
            assert_eq!(value["ownerMatchesOrganization"], true);
            let issue = review_create(root, CreateKind::Issue, "Fix bug", "Details").unwrap();
            fs::write(root.join("draft"), "local").unwrap();
            assert!(create_reviewed(root, &issue).is_err());
            fs::remove_file(root.join("draft")).unwrap();
            assert!(
                create_reviewed(root, &issue)
                    .unwrap()
                    .contains("example.invalid")
            );
            local(root, &["checkout", "-qb", "feature"]);
            assert!(create_reviewed(root, &issue).is_err());
            let sha_fixture =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("sha");
            fs::write(&sha_fixture, "0000000000000000000000000000000000000000").unwrap();
            assert!(review_create(root, CreateKind::PullRequest, "Feature", "Details").is_err());
            fs::remove_file(sha_fixture).unwrap();
            let pr = review_create(root, CreateKind::PullRequest, "Feature", "Details").unwrap();
            assert_eq!(pr.base, "main");
            assert!(
                create_reviewed(root, &pr)
                    .unwrap()
                    .contains("example.invalid")
            );
            assert!(review_create(root, CreateKind::Issue, &"가".repeat(100), "Details").is_ok());
            local(root, &["checkout", "--detach"]);
            assert!(review_create(root, CreateKind::Issue, "Detached", "Details").is_ok());
            let rerun = review_action(root, ReviewAction::Rerun, 42, "").unwrap();
            assert!(review_action(root, ReviewAction::Rerun, 12_345_678_901, "").is_ok());
            let gh_path =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("gh");
            let script = fs::read_to_string(&gh_path).unwrap();
            fs::write(
                &gh_path,
                script.replace("\"status\":\"completed\"", "\"status\":\"in_progress\""),
            )
            .unwrap();
            assert!(apply_action(root, &rerun).is_err());
            fs::write(
                &gh_path,
                script.replace(
                    "\"status\":\"completed\"}",
                    "\"status\":\"completed\",\"updated_at\":\"later\"}",
                ),
            )
            .unwrap();
            assert!(apply_action(root, &rerun).unwrap().contains("mock"));
            fs::write(&gh_path, script).unwrap();
            assert!(apply_action(root, &rerun).unwrap().contains("mock"));
            let comment = review_action(root, ReviewAction::Comment, 7, "Looks good").unwrap();
            assert!(apply_action(root, &comment).unwrap().contains("mock"));
            assert!(review_action(root, ReviewAction::Cancel, 42, "").is_err());
            let handoff = review_issue_handoff(root, 12).unwrap();
            assert_eq!(handoff.title, "Mock issue");
            let target = IssueTarget {
                root: handoff.root.clone(),
                repository: handoff.repository.clone(),
                head: handoff.head.clone(),
                issue: handoff.issue,
            };
            target.validate(root).unwrap();
            assert!(target.validate(root.parent().unwrap()).is_err());
            let mut mission = crate::mission::Mission::new(root, "Review").unwrap();
            mission
                .add("Reviewer", "Check", crate::mission::Engine::Codex, vec![])
                .unwrap();
            mission.bind_issue(target).unwrap();
            let approved = mission.preview(0).unwrap();
            assert!(approved.contains("#12"));
            assert!(confirm_issue_handoff(root, &handoff).is_ok());
            let edit = review_issue_edit(
                root,
                12,
                vec!["bug".into()],
                Some("alice".into()),
                Some(3),
                [false; 3],
            )
            .unwrap();
            assert_eq!(edit.current["labels"][0]["name"], "old");
            assert_eq!(edit.current["assignees"].as_array().unwrap().len(), 2);
            assert!(apply_issue_edit(root, &edit).is_ok());
            let labels_only =
                review_issue_edit(root, 12, vec!["bug".into()], None, None, [false; 3]).unwrap();
            assert!(apply_issue_edit(root, &labels_only).is_ok());
            let clear = review_issue_edit(root, 12, vec![], None, None, [true; 3]).unwrap();
            assert!(apply_issue_edit(root, &clear).is_ok());
            assert!(review_issue_edit(root, 12, vec![], None, None, [false; 3]).is_err());
            assert!(
                review_issue_edit(
                    root,
                    12,
                    vec!["bug".into()],
                    None,
                    None,
                    [true, false, false]
                )
                .unwrap_err()
                .contains("clear or a replacement")
            );
            let edit_script = fs::read_to_string(
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("gh"),
            )
            .unwrap();
            let gh_edit_path =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("gh");
            fs::write(
                &gh_edit_path,
                edit_script.replace("\"assignees\":[{\"login\":\"alice\"}]", "\"assignees\":[]"),
            )
            .unwrap();
            assert!(
                apply_issue_edit(root, &edit)
                    .unwrap_err()
                    .contains("assignee differed")
            );
            fs::write(
                &gh_edit_path,
                edit_script.replace("\"updated_at\":\"old\"", "\"updated_at\":\"new\""),
            )
            .unwrap();
            assert!(
                apply_issue_edit(root, &edit)
                    .unwrap_err()
                    .contains("changed")
            );
            fs::write(&gh_edit_path, edit_script).unwrap();
            let merge = review_merge(root, 7, MergeMethod::Squash).unwrap();
            assert_eq!(merge.base, "main");
            let gh_fixture =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("gh");
            let original_script = fs::read_to_string(&gh_fixture).unwrap();
            fs::write(
                &gh_fixture,
                original_script.replace("\"mergeable\":true", "\"mergeable\":false"),
            )
            .unwrap();
            assert!(review_merge(root, 7, MergeMethod::Squash).is_err());
            fs::write(
                &gh_fixture,
                original_script.replace("\"draft\":false", "\"draft\":true"),
            )
            .unwrap();
            assert!(review_merge(root, 7, MergeMethod::Squash).is_err());
            fs::write(
                &gh_fixture,
                original_script.replace("\"mergeable\":true", "\"mergeable\":null"),
            )
            .unwrap();
            assert!(
                review_merge(root, 7, MergeMethod::Squash)
                    .unwrap_err()
                    .contains("calculating")
            );
            fs::write(
                &gh_fixture,
                original_script.replace(
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "cccccccccccccccccccccccccccccccccccccccc",
                ),
            )
            .unwrap();
            assert!(
                merge_reviewed(root, &merge)
                    .unwrap_err()
                    .contains("changed")
            );
            fs::write(&gh_fixture, original_script).unwrap();
            assert!(
                merge_reviewed(root, &merge)
                    .unwrap()
                    .contains("Deployment status unknown")
            );
            let delivery = github_delivery_status(root).unwrap();
            assert_eq!(
                delivery["deployments"][0]["sha"],
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            );
            assert_eq!(delivery["deployments"][0]["status"], "success");
            assert_eq!(delivery["releases"][0]["targetLabel"], "main");
            let list = github_accessible_repositories(root).unwrap();
            assert_eq!(list["account"], "alice");
            assert_eq!(list["repositories"][0]["id"], 8123);
            assert_eq!(list["repositories"][0]["localOrigin"], true);
            let fork = github_fork_relationship(root).unwrap();
            assert_eq!(fork["parent"], "upstream/code");
            let security = github_projects_security(root).unwrap();
            assert_eq!(security["account"], "alice");
            assert_eq!(security["projects"][0]["title"], "Roadmap");
            assert_eq!(security["dependabot"][0]["severity"], "high");
            assert!(security["codeScanningError"].as_str().is_some());
            assert!(
                security["codeScanningError"]
                    .as_str()
                    .unwrap()
                    .contains("404")
            );
            assert_eq!(security["secretScanning"][0]["title"], "Token type");
            assert!(!security.to_string().contains("MUST_NOT_LEAK"));
            let gh_fixture =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("gh");
            let script = fs::read_to_string(&gh_fixture).unwrap();
            let original_projects = "{\"projects\":[{\"number\":3,\"title\":\"Roadmap\",\"closed\":false,\"secret\":\"MUST_NOT_LEAK\"}]}";
            let many = json!({"projects":(1..=21).map(|number| json!({"number":number,"title":"Project","closed":false})).collect::<Vec<_>>()}).to_string();
            assert!(script.contains(original_projects));
            fs::write(&gh_fixture, script.replace(original_projects, &many)).unwrap();
            let limited = github_projects_security(root).unwrap();
            assert_eq!(limited["projects"].as_array().unwrap().len(), 20);
            assert_eq!(limited["projectsTruncated"], true);
            fs::write(&gh_fixture, &script).unwrap();
            let flipped = script.replace("'api user') echo '{\"login\":\"alice\"}'", "'api user') if [ -f \"${0%/*}/active-bob\" ]; then echo '{\"login\":\"bob\"}'; else echo '{\"login\":\"alice\"}'; fi")
                .replace("MUST_NOT_LEAK\"}]}' ;;", "MUST_NOT_LEAK\"}]}' ; if [ -f \"${0%/*}/flip-on-project\" ]; then touch \"${0%/*}/active-bob\"; fi ;;");
            let flip_marker = gh_fixture.parent().unwrap().join("flip-on-project");
            fs::write(&flip_marker, "flip").unwrap();
            fs::write(&gh_fixture, flipped).unwrap();
            assert!(
                github_projects_security(root)
                    .unwrap_err()
                    .contains("changed")
            );
            fs::remove_file(flip_marker).unwrap();
            fs::remove_file(gh_fixture.parent().unwrap().join("active-bob")).unwrap();
            fs::write(&gh_fixture, script).unwrap();
            let cache = PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap())
                .join("repo-cache.json");
            save_repository_cache(&cache, &list).unwrap();
            fs::write(
                cache.with_extension(format!("{}.tmp", std::process::id())),
                "stale",
            )
            .unwrap();
            save_repository_cache(&cache, &list).unwrap();
            assert_eq!(load_repository_cache(&cache).unwrap(), list);
            assert!(load_repository_cache(&cache.with_extension("missing")).is_err());
            fs::write(root.join("a"), "changed").unwrap();
            local(root, &["add", "a"]);
            local(root, &["commit", "-qm", "advance"]);
            assert!(mission.preview(0).is_err());
            assert!(
                confirm_issue_handoff(root, &handoff)
                    .unwrap_err()
                    .contains("changed")
            );
            local(
                root,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/Club/Code.git",
                ],
            );
            assert!(review_issue_handoff(root, 12).is_ok());
            local(
                root,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/other/code.git",
                ],
            );
            assert!(confirm_issue_handoff(root, &handoff).is_err());
            let switch = review_account_switch(root, "BOB").unwrap();
            assert_eq!(switch.current, "alice");
            assert_eq!(switch.target, "bob");
            assert!(review_account_switch(root, "alice_corp").is_ok());
            local(
                root,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/club/code.git",
                ],
            );
            assert!(switch_account_reviewed(root, &switch).is_err());
            local(
                root,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/other/code.git",
                ],
            );
            let marker =
                PathBuf::from(std::env::var_os("KITWEFT_GH_MOCK_BIN").unwrap()).join("active-bob");
            fs::write(&marker, "changed").unwrap();
            assert!(switch_account_reviewed(root, &switch).is_err());
            fs::remove_file(&marker).unwrap();
            switch_account_reviewed(root, &switch).unwrap();
            assert!(marker.exists());
            return;
        }
        let root = std::env::temp_dir().join(format!("kitweft-account-{}", std::process::id()));
        let bin = root.with_extension("bin");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&bin).unwrap();
        local(&root, &["init", "-q"]);
        local(&root, &["config", "user.name", "Test"]);
        local(&root, &["config", "user.email", "test@example.invalid"]);
        local(&root, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        fs::write(root.join("a"), "data").unwrap();
        local(&root, &["add", "a"]);
        local(&root, &["commit", "-qm", "initial"]);
        local(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/club/code.git",
            ],
        );
        let gh = bin.join("gh");
        fs::write(&gh, "#!/bin/sh\ncase \"$*\" in\n'api user') echo '{\"login\":\"alice\"}' ;;\n'api user/orgs?per_page=100') echo '[{\"login\":\"club\"}]' ;;\n'api repos/club/code') echo '{\"default_branch\":\"main\"}' ;;\n'api repos/club/code/git/ref/heads/feature') if [ -f \"${0%/*}/sha\" ]; then sha=$(cat \"${0%/*}/sha\"); else sha=$(git -C \"$KITWEFT_ACCOUNT_TEST_ROOT\" rev-parse HEAD); fi; printf '{\"object\":{\"sha\":\"%s\"}}\\n' \"$sha\" ;;\n'issue create'*|'pr create'*) echo 'https://example.invalid/mock' ;;\n*) exit 1 ;;\nesac\n").unwrap();
        let script = fs::read_to_string(&gh).unwrap();
        let script=script.replace("'issue create'*|'pr create'*)",r#"'api --method GET repos/club/code/pulls/1'[12]'/files?per_page=100&page=1 --jq '*) echo '[{"filename":"common.rs","status":"modified"}]' ;;
'api --method GET repos/club/code/pulls/1'[12]' --jq '*) id=${4##*/}; printf '{"number":%s,"state":"open","changed_files":1,"head":{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"base":{"ref":"main","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","repo":{"full_name":"club/code"}}}\n' "$id" ;;
'issue create'*|'pr create'*)"#);
        let script = script.replace("'issue create'*|'pr create'*)", "'api repos/club/code/actions/runs/42') echo '{\"id\":42,\"status\":\"completed\"}' ;;\n'api repos/club/code/actions/runs/12345678901') echo '{\"id\":12345678901,\"status\":\"completed\"}' ;;\n'api repos/club/code/pulls/7') echo '{\"number\":7,\"state\":\"open\"}' ;;\n'api --method POST'*) echo 'mock action' ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("'issue create'*|'pr create'*)", "'api repos/club/code/issues/12'|'api repos/Club/Code/issues/12') echo '{\"number\":12,\"state\":\"open\",\"title\":\"Mock issue\",\"body\":\"Body\",\"html_url\":\"https://github.com/club/code/issues/12\"}' ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("\"html_url\":\"https://github.com/club/code/issues/12\"}", "\"html_url\":\"https://github.com/club/code/issues/12\",\"updated_at\":\"old\",\"labels\":[{\"name\":\"old\"}],\"assignees\":[],\"milestone\":null}");
        let script = script.replace("\"assignees\":[],\"milestone\":null}", "\"assignees\":[{\"login\":\"bob\"},{\"login\":\"carol\"}],\"milestone\":{\"number\":3}}");
        let script = script.replace("'issue create'*|'pr create'*)", "'api --method PATCH repos/club/code/issues/12 --input '*) if grep -q '\"labels\":\\[\\]' \"$6\"; then grep -q '\"assignees\":\\[\\]' \"$6\" || exit 1; grep -q '\"milestone\":null' \"$6\" || exit 1; echo '{\"number\":12,\"labels\":[],\"assignees\":[],\"milestone\":null}'; else grep -q '\"labels\":\\[\"bug\"\\]' \"$6\" || exit 1; if grep -q '\"assignees\"' \"$6\"; then grep -q '\"milestone\":3' \"$6\" || exit 1; echo '{\"number\":12,\"labels\":[{\"name\":\"bug\"}],\"assignees\":[{\"login\":\"alice\"}],\"milestone\":{\"number\":3}}'; else ! grep -q '\"milestone\"' \"$6\" || exit 1; echo '{\"number\":12,\"labels\":[{\"name\":\"bug\"}]}'; fi; fi ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("{\"number\":7,\"state\":\"open\"}", "{\"number\":7,\"state\":\"open\",\"draft\":false,\"mergeable\":true,\"title\":\"Mock PR\",\"head\":{\"sha\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"},\"base\":{\"ref\":\"main\"}}");
        let script = script.replace("'api --method POST'*)", "'api --method PUT'*) echo '{\"merged\":true,\"sha\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}' ;;\n'api --method POST'*)");
        let script = script.replace("'issue create'*|'pr create'*)", "'api --method GET repos/club/code/deployments?per_page=10') echo '[{\"id\":9,\"sha\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"environment\":\"production\",\"created_at\":\"2026-01-01T00:00:00Z\"}]' ;;\n'api --method GET repos/club/code/deployments/9/statuses?per_page=20') echo '[{\"deployment_id\":9,\"state\":\"success\",\"created_at\":\"2026-01-01T00:01:00Z\"}]' ;;\n'api --method GET repos/club/code/releases?per_page=10') echo '[{\"tag_name\":\"v1\",\"target_commitish\":\"main\"}]' ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("'issue create'*|'pr create'*)", "'api --method GET user/repos?per_page=100&affiliation=owner,collaborator,organization_member') echo '[{\"id\":8123,\"full_name\":\"club/code\",\"private\":true,\"updated_at\":\"2026-01-01\"}]' ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("'api repos/club/code') echo '{\"default_branch\":\"main\"}'", "'api repos/club/code') echo '{\"default_branch\":\"main\",\"full_name\":\"club/code\",\"fork\":true,\"parent\":{\"full_name\":\"upstream/code\"},\"source\":{\"full_name\":\"upstream/code\"}}'");
        let script = script.replace("'issue create'*|'pr create'*)", "'auth status --hostname github.com --no-refresh --json hosts --jq '*) if [ -f \"${0%/*}/active-bob\" ]; then echo '[{\"login\":\"alice\",\"active\":false},{\"login\":\"bob\",\"active\":true}]'; else echo '[{\"login\":\"alice\",\"active\":true},{\"login\":\"bob\",\"active\":false}]'; fi ;;\n'auth switch --hostname github.com --user bob') touch \"${0%/*}/active-bob\" ;;\n'issue create'*|'pr create'*)");
        let script = script
            .replace(
                "{\"login\":\"bob\",\"active\":false}]",
                "{\"login\":\"bob\",\"active\":false},{\"login\":\"alice_corp\",\"active\":false}]",
            )
            .replace(
                "{\"login\":\"bob\",\"active\":true}]",
                "{\"login\":\"bob\",\"active\":true},{\"login\":\"alice_corp\",\"active\":false}]",
            );
        let script = script.replace("organization_member')", "organization_member'*)");
        let script = script.replace("'issue create'*|'pr create'*)", "'project list --owner club --format json --limit 20 --jq '*) echo '{\"projects\":[{\"number\":3,\"title\":\"Roadmap\",\"closed\":false,\"secret\":\"MUST_NOT_LEAK\"}]}' ;;\n'api --method GET repos/club/code/dependabot/alerts?'*) echo '[{\"number\":1,\"state\":\"open\",\"title\":\"Update\",\"severity\":\"high\",\"secret\":\"MUST_NOT_LEAK\"}]' ;;\n'api --method GET repos/club/code/code-scanning/alerts?'*) exit 1 ;;\n'api --method GET repos/club/code/secret-scanning/alerts?'*) echo '[{\"number\":2,\"state\":\"open\",\"title\":\"Token type\",\"secret\":\"MUST_NOT_LEAK\"}]' ;;\n'issue create'*|'pr create'*)");
        let script = script.replace("--limit 20 --jq", "--limit 21 --jq")
            .replace("'api --method GET repos/club/code/code-scanning/alerts?'*) exit 1", "'api --method GET repos/club/code/code-scanning/alerts?'*) echo 'HTTP 404' >&2; exit 1");
        let script = script.replace("'api --method GET repos/club/code/code-scanning/alerts?'*) echo 'HTTP 404' >&2; exit 1", "'api --method GET repos/club/code/code-scanning/alerts?'*) case \"$*\" in *security_severity_level*) echo 'HTTP 404' >&2 ;; *) echo 'projection mismatch' >&2 ;; esac; exit 1");
        let script = script.replace("{\"deployment_id\":9,\"state\":\"success\",\"created_at\":\"2026-01-01T00:01:00Z\"}", "{\"id\":2,\"deployment_url\":\"https://api.github.com/repos/club/code/deployments/9\",\"state\":\"success\",\"created_at\":\"2026-01-01T00:01:00Z\"},{\"id\":1,\"deployment_url\":\"https://api.github.com/repos/club/code/deployments/9\",\"state\":\"in_progress\",\"created_at\":\"2026-01-01T00:01:00Z\"}");
        fs::write(&gh, script).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .env(FLAG, &root)
            .env("KITWEFT_GH_MOCK_BIN", &bin)
            .args([
                "--exact",
                "remote::tests::account_overview_calls_only_mocked_gh",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(bin).unwrap();
    }

    fn local(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[cfg(unix)]
    #[test]
    fn inbox_and_run_logs_are_repo_scoped_get_requests() {
        use std::os::unix::fs::PermissionsExt;
        if let Some(root) = std::env::var_os("KITWEFT_GH_TEST") {
            let root = std::path::PathBuf::from(root);
            if std::env::var_os("KITWEFT_GH_MISSING_MOCK").is_some() {
                assert!(gh_executable(&root).is_err());
                return;
            }
            let inbox = github_inbox(&root).unwrap();
            if std::env::var_os("KITWEFT_GH_FAIL_ISSUE").is_some() {
                assert!(inbox["issues"].as_array().unwrap().is_empty());
                assert!(inbox["issuesError"].as_str().is_some());
            } else {
                assert_eq!(inbox["issues"][0]["number"], 12);
            }

            assert_eq!(inbox["releases"][0]["tagName"], "v1");
            if std::env::var_os("KITWEFT_GH_FAIL_API").is_some() {
                assert!(inbox["notifications"].as_array().unwrap().is_empty());
                assert!(inbox["notificationsError"].as_str().is_some());
            } else {
                assert_eq!(inbox["notifications"][0]["subject"]["title"], "Review");
            }
            assert_eq!(github_run_log(&root, 123).unwrap(), "step passed\n");
            assert!(github_run_log(&root, 0).is_err());
            let calls = fs::read_to_string(root.join("gh-calls.txt")).unwrap();
            assert!(
                calls
                    .lines()
                    .all(|line| line.contains("github.com/example/project")
                        || line.contains("repos/example/project/notifications?per_page=20"))
            );
            assert!(calls.lines().any(|line| {
                line.contains("api --method GET repos/example/project/notifications?per_page=20")
            }));
            assert!(
                calls
                    .lines()
                    .any(|line| line.contains("run view 123 -R github.com/example/project --log"))
            );
            return;
        }
        let root = std::env::temp_dir().join(format!("kitweft-gh-mock-{}", std::process::id()));
        let bin = root.with_extension("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        local(&root, &["init", "-q"]);
        local(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
        let script = bin.join("gh");
        let system_git = Command::new("which").arg("git").output().unwrap();
        assert!(system_git.status.success());
        std::os::unix::fs::symlink(
            String::from_utf8(system_git.stdout).unwrap().trim(),
            bin.join("git"),
        )
        .unwrap();
        fs::write(&script,format!("#!/bin/sh\nprintf '%s\n' \"$*\" >> '{}'\ncase \"$1 $2\" in\n'issue list') [ -z \"$KITWEFT_GH_FAIL_ISSUE\" ] || exit 1; echo '[{{\"number\":12,\"title\":\"Bug\"}}]' ;;\n'release list') echo '[{{\"tagName\":\"v1\"}}]' ;;\n'api --method') [ -z \"$KITWEFT_GH_FAIL_API\" ] || exit 1; echo '[{{\"subject\":{{\"title\":\"Review\"}}}}]' ;;\n'run view') echo 'step passed' ;;\n*) exit 1 ;;\nesac\n",root.join("gh-calls.txt").display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        // An isolated PATH makes an accidental real gh invocation impossible.
        let path = bin.to_str().unwrap().to_owned();
        let status = Command::new(std::env::current_exe().unwrap())
            .env("KITWEFT_GH_TEST", &root)
            .env("KITWEFT_GH_MOCK_BIN", &bin)
            .env("PATH", &path)
            .args([
                "--exact",
                "remote::tests::inbox_and_run_logs_are_repo_scoped_get_requests",
            ])
            .status()
            .unwrap();
        let missing = Command::new(std::env::current_exe().unwrap())
            .env("KITWEFT_GH_TEST", &root)
            .env("KITWEFT_GH_MOCK_BIN", bin.join("missing"))
            .env("KITWEFT_GH_MISSING_MOCK", "1")
            .env("PATH", &path)
            .args([
                "--exact",
                "remote::tests::inbox_and_run_logs_are_repo_scoped_get_requests",
            ])
            .status()
            .unwrap();
        assert!(missing.success());
        for flag in ["KITWEFT_GH_FAIL_API", "KITWEFT_GH_FAIL_ISSUE"] {
            let result = Command::new(std::env::current_exe().unwrap())
                .env("KITWEFT_GH_TEST", &root)
                .env("KITWEFT_GH_MOCK_BIN", &bin)
                .env("PATH", &path)
                .env(flag, "1")
                .args([
                    "--exact",
                    "remote::tests::inbox_and_run_logs_are_repo_scoped_get_requests",
                ])
                .status()
                .unwrap();
            assert!(result.success());
        }
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(bin).unwrap();
        assert!(status.success());
    }

    #[test]
    fn inbox_scope_uses_only_selected_github_origin() {
        assert_eq!(
            github_slug("https://github.com/example/project/").unwrap(),
            "github.com/example/project"
        );
        assert_eq!(
            github_slug("https://github.com/example/project.git").unwrap(),
            "github.com/example/project"
        );
        assert_eq!(
            github_slug("git@github.com:example/project.git").unwrap(),
            "github.com/example/project"
        );
        assert_eq!(
            github_slug("ssh://git@github.com/example/project").unwrap(),
            "github.com/example/project"
        );
        for url in [
            "https://user:token@github.com/example/project",
            "https://evil.example/example/project",
            "https://github.com/a/b/extra",
            "git@github.com:../repo",
            "https://github.com/a/b?token=x",
        ] {
            assert!(github_slug(url).is_err(), "{url}");
        }
    }

    #[test]
    fn local_bare_remote_round_trip_preserves_dirty_files() {
        let base = std::env::temp_dir().join(format!(
            "kitweft-remote-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        let bare = base.join("origin.git");
        let source = base.join("source");
        let checkout = base.join("checkout");
        fs::create_dir(&bare).unwrap();
        fs::create_dir(&source).unwrap();
        local(&bare, &["init", "--bare", "-q", "--initial-branch=main"]);
        local(&source, &["init", "-q", "--initial-branch=main"]);
        local(&source, &["config", "user.name", "Test"]);
        local(&source, &["config", "user.email", "test@example.invalid"]);
        local(&source, &["config", "core.autocrlf", "false"]);
        fs::write(source.join("a.txt"), "one\n").unwrap();
        local(&source, &["add", "a.txt"]);
        local(&source, &["commit", "-qm", "one"]);
        local(
            &source,
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );
        local(&source, &["push", "-q", "-u", "origin", "main"]);
        assert_eq!(
            clone_repo(bare.to_str().unwrap(), &checkout).unwrap(),
            checkout.display().to_string()
        );
        local(&checkout, &["config", "core.autocrlf", "false"]);
        assert!(push_target(&checkout).unwrap().contains("origin/main"));
        assert!(clone_repo(bare.to_str().unwrap(), &checkout).is_err());
        fs::write(checkout.join("user-draft.txt"), "keep me").unwrap();
        fs::write(source.join("a.txt"), "two\n").unwrap();
        local(&source, &["add", "a.txt"]);
        local(&source, &["commit", "-qm", "two"]);
        local(&source, &["push", "-q", "origin", "main"]);
        fetch(&checkout).unwrap();
        local(&checkout, &["config", "merge.autoStash", "true"]);
        local(&checkout, &["update-index", "--assume-unchanged", "a.txt"]);
        assert!(pull_ff(&checkout).is_err());
        local(
            &checkout,
            &["update-index", "--no-assume-unchanged", "a.txt"],
        );
        fs::write(checkout.join("a.txt"), "local draft\n").unwrap();
        assert!(pull_ff(&checkout).is_err());
        assert_eq!(
            fs::read_to_string(checkout.join("a.txt")).unwrap(),
            "local draft\n"
        );
        fs::write(checkout.join("a.txt"), "one\n").unwrap();
        pull_ff(&checkout).unwrap();
        assert_eq!(fs::read_to_string(checkout.join("a.txt")).unwrap(), "two\n");
        assert_eq!(
            fs::read_to_string(checkout.join("user-draft.txt")).unwrap(),
            "keep me"
        );
        local(&checkout, &["config", "user.name", "Test"]);
        local(&checkout, &["config", "user.email", "test@example.invalid"]);
        fs::write(checkout.join("b.txt"), "three\n").unwrap();
        local(&checkout, &["add", "b.txt"]);
        local(&checkout, &["commit", "-qm", "three"]);
        let reviewed = push_target(&checkout).unwrap();
        let second = base.join("second.git");
        fs::create_dir(&second).unwrap();
        local(&second, &["init", "--bare", "-q", "--initial-branch=main"]);
        local(
            &checkout,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                second.to_str().unwrap(),
            ],
        );
        let second_review = push_target(&checkout).unwrap();
        assert!(second_review.contains(second.to_str().unwrap()));
        assert!(push_reviewed(&checkout, &reviewed).is_err());
        local(
            &checkout,
            &[
                "remote",
                "set-url",
                "--add",
                "--push",
                "origin",
                bare.to_str().unwrap(),
            ],
        );
        assert!(push_target(&checkout).is_err());
        assert!(push_reviewed(&checkout, &second_review).is_err());
        local(
            &checkout,
            &["config", "--local", "--unset-all", "remote.origin.pushurl"],
        );
        local(
            &checkout,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                second.to_str().unwrap(),
            ],
        );
        fs::write(checkout.join("c.txt"), "changed HEAD\n").unwrap();
        local(&checkout, &["add", "c.txt"]);
        local(&checkout, &["commit", "-qm", "four"]);
        assert!(push_reviewed(&checkout, &second_review).is_err());
        push_reviewed(&checkout, &push_target(&checkout).unwrap()).unwrap();
        assert_eq!(local(&second, &["show", "main:b.txt"]), "three");
        assert!(local(&bare, &["ls-tree", "-r", "main", "b.txt"]).is_empty());
        assert_eq!(
            fs::read_to_string(checkout.join("user-draft.txt")).unwrap(),
            "keep me"
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn reviewed_destinations_cannot_collapse_to_one_redacted_string() {
        for url in [
            "http://user@host/path",
            "HTTPS://user:pass@host/path",
            "ssh://user:secret@host/path",
        ] {
            assert!(validate_push_url(url).is_err());
        }
        let url = "ssh://git@github.com/example/one.git";
        assert!(validate_push_url(url).is_ok());
        assert_ne!(
            format_target("main", "a", url),
            format_target("main", "a", "ssh://git@github.com/example/two.git")
        );
    }

    #[test]
    fn rejects_existing_destination_and_bad_root() {
        let existing = std::env::temp_dir();
        assert!(clone_repo("local", &existing).is_err());
        assert!(fetch(&existing).is_err());
        assert!(pull_ff(&existing).is_err());
        assert!(push(&existing).is_err());
        assert!(github_status(&existing).is_err());
        assert!(
            clone_repo(
                "https://secret@github.com/org/repo.git",
                &existing.join("x")
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn timeout_returns_while_child_holds_output_pipes() {
        let started = Instant::now();
        let args = [OsString::from("-c"), OsString::from("sleep 30 & wait")];
        assert!(
            run_with_timeout(
                "/bin/sh",
                &std::env::temp_dir(),
                &args,
                Duration::from_millis(100)
            )
            .unwrap_err()
            .contains("timed out")
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn successful_large_output_is_truncated_without_failing() {
        let args = [
            OsString::from("-c"),
            OsString::from("dd if=/dev/zero bs=1024 count=700 2>/dev/null"),
        ];
        let output = run_with_timeout(
            "/bin/sh",
            &std::env::temp_dir(),
            &args,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(output.len(), LIMIT as usize);
    }

    #[test]
    fn relative_clone_uses_selected_parent_once() {
        const FIXTURE: &str = "KITWEFT_RELATIVE_CLONE_ROOT";
        if let Some(base) = std::env::var_os(FIXTURE) {
            let base = Path::new(&base);
            std::env::set_current_dir(base).unwrap();
            assert!(clone_repo("origin.git", Path::new("checkout")).is_ok());
            assert!(base.join("checkout/.git").exists());
            assert!(!base.join("checkout/checkout").exists());
            return;
        }
        let base = std::env::temp_dir().join(format!(
            "kitweft-relative-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        let bare = base.join("origin.git");
        fs::create_dir(&bare).unwrap();
        local(&bare, &["init", "--bare", "-q", "--initial-branch=main"]);
        let status = Command::new(std::env::current_exe().unwrap())
            .env(FIXTURE, &base)
            .args([
                "--exact",
                "remote::tests::relative_clone_uses_selected_parent_once",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        fs::remove_dir_all(base).unwrap();
    }
}
