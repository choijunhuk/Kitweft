use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::{author, remote, remote::batch};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

enum BatchReview {
    Clone(batch::CloneReview),
    Fetch(batch::FetchReview),
}

enum Operation {
    Clone(String, PathBuf),
    Fetch,
    SetAuthor(author::Review),
    Pull,
    Push(String),
    GitHub,
    Account,
    Inbox,
    RunLog(u64),
    Delivery,
    RepoList,
    Fork,
    ProjectsSecurity,
}
type IssueEditInput = (u64, Vec<String>, Option<String>, Option<u64>, [bool; 3]);

#[derive(Clone, Debug)]
pub struct PrepareCi(pub String);
impl EventEmitter<PrepareCi> for Remotes {}
pub struct PrepareIssue(pub remote::IssueHandoff);
impl EventEmitter<PrepareIssue> for Remotes {}

pub struct Remotes {
    root: PathBuf,
    url: Entity<TextInput>,
    folder: Entity<TextInput>,
    author_name: Entity<TextInput>,
    author_email: Entity<TextInput>,
    author_review: Option<author::Review>,
    ci_review: Option<remote::ci::CiReview>,
    busy: bool,
    message: String,
    confirmation: Option<String>,
    prs: Vec<String>,
    runs: Vec<String>,
    run_ids: Vec<Option<u64>>,
    focused_failure: Option<u64>,
    issues: Vec<String>,
    issue_ids: Vec<Option<u64>>,
    issue_review: Option<remote::IssueHandoff>,
    releases: Vec<String>,
    delivery_snapshot: Option<Value>,
    deployments: Vec<String>,
    delivery_releases: Vec<String>,
    repo_offset: usize,
    repositories: Vec<(String, String)>,
    repository_snapshot: Option<Value>,
    comparison_snapshot: Option<Value>,
    rename_baseline: Option<Value>,
    comparison_offline: bool,
    clone_paths_input: Entity<TextInput>,
    batch_clone_input: Entity<TextInput>,
    batch_clone_review: Option<batch::CloneReview>,
    batch_fetch_review: Option<batch::FetchReview>,
    batch_review_input: String,
    batch_review_account: Option<String>,
    batch_review_parent: Option<PathBuf>,
    clone_comparison: Option<Value>,
    clone_parent_input: Entity<TextInput>,
    clone_parent_preference: Option<(String, PathBuf)>,
    repository_source: String,
    fork_summary: String,
    projects_security: Vec<String>,
    projects_security_errors: Vec<String>,
    projects_security_scope: String,
    origin_input: Entity<TextInput>,
    origin_review: Option<remote::OriginReview>,
    alerts: Vec<String>,
    log: String,
    log_run: Option<u64>,
    inbox_error: String,
    issues_error: String,
    releases_error: String,
    inbox_stale: bool,
    account: Option<Value>,
    last_status: Option<(Value, Instant)>,
    status_stale: bool,
    create_title: Entity<TextInput>,
    create_body: Entity<TextInput>,
    create_review: Option<remote::CreateReview>,
    pair: Entity<TextInput>,
    overlap: Option<(String, String)>,
    action_id: Entity<TextInput>,
    action_body: Entity<TextInput>,
    action_review: Option<remote::ActionReview>,
    merge_review: Option<remote::MergeReview>,
    edit_issue_id: Entity<TextInput>,
    edit_labels: Entity<TextInput>,
    edit_assignee: Entity<TextInput>,
    edit_milestone: Entity<TextInput>,
    issue_edit_review: Option<remote::IssueEditReview>,
    clear_issue_fields: [bool; 3],
    switch_login: Entity<TextInput>,
    switch_review: Option<remote::AccountSwitchReview>,
}

fn clone_input(url: &str, name: &str, root: &Path) -> Result<(String, PathBuf), String> {
    let url = url.trim();
    let https = url.starts_with("https://")
        && url[8..]
            .split('/')
            .next()
            .is_some_and(|host| !host.is_empty() && !host.contains('@'));
    let ssh = url.starts_with("git@github.com:");
    if !(https || ssh)
        || url.chars().any(char::is_control)
        || url.contains(char::is_whitespace)
        || url.contains(['?', '#'])
    {
        return Err("Use an HTTPS URL without credentials or a GitHub SSH URL".into());
    }
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err("Choose one new folder name".into());
    }
    let destination = root.join(name);
    if destination.exists() || destination.symlink_metadata().is_ok() {
        return Err("Destination already exists".into());
    }
    Ok((url.into(), destination))
}

fn preferred_clone_parent<'a>(
    account: Option<&str>,
    preference: Option<&'a (String, PathBuf)>,
    fallback: &'a Path,
) -> &'a Path {
    preference
        .filter(|(stored, _)| account == Some(stored.as_str()))
        .map(|(_, path)| path.as_path())
        .unwrap_or(fallback)
}

fn task_summary(link: &Value, status: &Value, delivery: Option<&Value>) -> Option<String> {
    let repository = status["repository"].as_str().filter(|s| !s.is_empty())?;
    let sha = link["commit"]
        .as_str()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    if link["repository"] != repository {
        return None;
    }
    let mut parts = vec![format!(
        "Issue #{} · run:{} · {sha}",
        link["issue"].as_u64()?,
        link["run"].as_i64()?
    )];
    parts.push(link["test"].as_i64().map_or_else(
        || "Local test unknown".into(),
        |id| format!("Local tree test at link time · test:{id}"),
    ));
    for (field, key, label, number) in [
        ("pullRequests", "headRefOid", "PR", "number"),
        ("runs", "headSha", "CI", "databaseId"),
    ] {
        let mut matched = false;
        for item in status[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item[key] == sha)
        {
            if let Some(id) = item[number].as_u64().filter(|v| *v > 0) {
                matched = true;
                let state = item["conclusion"]
                    .as_str()
                    .or(item["status"].as_str())
                    .or(item["state"].as_str())
                    .unwrap_or("unknown");
                parts.push(format!("{label} #{id} · {state}"));
            }
        }
        if !matched {
            parts.push(format!("No recent {label} match"));
        }
    }
    if let Some(snapshot) = delivery.filter(|v| v["repository"] == repository) {
        let mut matched = false;
        for item in snapshot["deployments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["sha"] == sha)
        {
            matched = true;
            parts.push(format!(
                "Deployment #{} · {} · {}",
                item["id"],
                item["environment"].as_str().unwrap_or("unknown"),
                item["status"].as_str().unwrap_or("unknown")
            ));
        }
        if !matched {
            parts.push("No recent deployment match".into());
        }
    } else {
        parts.push("Deployment not checked".into());
    }
    Some(parts.join(" · "))
}

fn failed_rows(status: &Value, ids: &[Option<u64>], labels: &[String]) -> Vec<(u64, String)> {
    let Some(rows) = status["runs"].as_array() else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .take(20)
        .enumerate()
        .filter_map(|(index, run)| {
            let id = run["databaseId"].as_u64().filter(|id| *id > 0)?;
            if ids.get(index).copied().flatten() != Some(id)
                || !seen.insert(id)
                || !matches!(
                    run["conclusion"].as_str(),
                    Some("failure" | "timed_out" | "action_required")
                )
            {
                return None;
            }
            Some((id, labels.get(index)?.clone()))
        })
        .collect()
}

fn run_links(status: &Value, index: usize, delivery: Option<&Value>) -> String {
    let Some(sha) = status["runs"][index]["headSha"]
        .as_str()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return "Commit unknown".into();
    };
    let mut parts = vec![format!("Commit {sha}")];
    for pr in status["pullRequests"].as_array().into_iter().flatten() {
        if pr["headRefOid"].as_str() == Some(sha)
            && let Some(n) = pr["number"].as_u64()
        {
            parts.push(format!("PR #{n} head"));
        }
    }
    let Some(d) = delivery.filter(|d| {
        status["repository"]
            .as_str()
            .is_some_and(|repo| !repo.is_empty() && d["repository"] == repo)
    }) else {
        parts.push("Deployment not checked for this repository".into());
        return parts.join(" · ");
    };
    let prior = parts.len();
    for item in d["deployments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["sha"].as_str() == Some(sha))
    {
        parts.push(format!(
            "{} deployment #{} · {}",
            item["environment"]
                .as_str()
                .unwrap_or("Unknown environment"),
            item["id"],
            item["status"].as_str().unwrap_or("status unknown")
        ));
    }
    if parts.len() == prior {
        parts.push("No match in recent deployments".into());
    }
    parts.join(" · ")
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn task_link_keeps_build_and_deployment_results_separate() {
    let sha = "a".repeat(40);
    let mut link = serde_json::json!({"repository":"github.com/a/repo","issue":4,"run":19,"commit":sha,"test":12});
    let status = serde_json::json!({"repository":"github.com/a/repo","pullRequests":[{"number":22,"headRefOid":sha}],"runs":[{"headSha":sha,"databaseId":8,"conclusion":"success"},{"headSha":"a".repeat(39)+"b","databaseId":9,"conclusion":"failure"}]});
    let mut delivery = serde_json::json!({"repository":"github.com/a/repo","deployments":[{"sha":sha,"id":32,"status":"failure","environment":"production"}]});
    let summary = task_summary(&link, &status, Some(&delivery)).unwrap();
    for part in [
        "Issue #4",
        "run:19",
        "test:12",
        "PR #22",
        "CI #8 · success",
        "Deployment #32 · production · failure",
    ] {
        assert!(summary.contains(part), "{summary}");
    }
    assert!(!summary.contains("CI #9"));
    delivery["repository"] = serde_json::json!("github.com/b/repo");
    assert!(
        task_summary(&link, &status, Some(&delivery))
            .unwrap()
            .contains("Deployment not checked")
    );
    link["commit"] = serde_json::json!("aaaaaaaa");
    assert!(task_summary(&link, &status, None).is_none());
    link["commit"] = serde_json::json!(sha);
    link["repository"] = serde_json::json!("github.com/c/repo");
    assert!(task_summary(&link, &status, None).is_none());
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn delivery_links_require_repository_and_full_commit() {
    let sha = "a".repeat(40);
    let mut s = serde_json::json!({"repository":"github.com/a/b","runs":[{"headSha":sha,"conclusion":"success"}],"pullRequests":[{"number":2,"headRefOid":sha}]});
    let mut d = serde_json::json!({"repository":"github.com/a/b","deployments":[{"sha":sha,"id":4,"environment":"test","status":"failure"},{"sha":"a".repeat(39)+"b","status":"success"}]});
    let text = run_links(&s, 0, Some(&d));
    assert!(
        text.contains("PR #2")
            && text.contains("test deployment #4 · failure")
            && !text.contains("success")
    );
    d["repository"] = serde_json::json!("github.com/a/c");
    assert!(run_links(&s, 0, Some(&d)).contains("not checked"));
    s["runs"][0]["headSha"] = serde_json::json!("aaaaaaa");
    assert_eq!(run_links(&s, 0, Some(&d)), "Commit unknown");
}

fn clone_summary(item: &Value) -> String {
    let status = &item["status"];
    let Some(branch) = status["branch"].as_str() else {
        return "Local status unavailable".into();
    };
    let tracking = match (
        status["upstream"].as_str(),
        status["ahead"].as_u64(),
        status["behind"].as_u64(),
    ) {
        (Some(up), Some(a), Some(b)) => format!("{up} · {a} ahead · {b} behind"),
        (Some(up), _, _) => format!("{up} · tracking counts unavailable"),
        _ => "No upstream".into(),
    };
    format!(
        "{branch} · {tracking} · {} changed · {} conflicts",
        status["changed"], status["conflicts"]
    )
}

fn repo_badges(item: &Value) -> String {
    let mut badges = String::new();
    if item["archived"] == true {
        badges.push_str(" · archived");
    }
    if item["fork"] == true {
        badges.push_str(" · fork");
    }
    badges
}

fn summaries(value: &Value, field: &str) -> Vec<String> {
    value[field]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .map(|item| {
            if field == "pullRequests" {
                format!(
                    "#{}  {}  [{}]",
                    item["number"],
                    item["title"].as_str().unwrap_or("Untitled"),
                    item["headRefName"].as_str().unwrap_or("")
                )
            } else {
                format!(
                    "#{}  {}  {}  [{}]",
                    item["databaseId"],
                    item["status"].as_str().unwrap_or("Unknown"),
                    item["conclusion"].as_str().unwrap_or(""),
                    item["headBranch"].as_str().unwrap_or("")
                )
            }
        })
        .collect()
}

fn log_preview(log: &str) -> String {
    if log.chars().count() <= 100_000 {
        return log.into();
    }
    let mut shown = log.chars().take(100_000).collect::<String>();
    shown.push_str("\n[Display truncated after 100,000 characters]");
    shown
}

fn inbox_items(value: &Value, kind: &str) -> Vec<String> {
    value[kind]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .map(|entry| match kind {
            "issues" => format!(
                "#{}  {}",
                entry["number"],
                entry["title"].as_str().unwrap_or("Untitled")
            ),
            "releases" => format!(
                "{}  {}",
                entry["tagName"].as_str().unwrap_or(""),
                entry["name"].as_str().unwrap_or("")
            ),
            _ => format!(
                "{}  {}",
                entry["subject"]["type"].as_str().unwrap_or("Notice"),
                entry["subject"]["title"].as_str().unwrap_or("")
            ),
        })
        .collect()
}

fn security_rows(value: &Value) -> (Vec<String>, Vec<String>) {
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for item in value["projects"].as_array().into_iter().flatten() {
        rows.push(format!(
            "Owner Project #{} · {} · {}",
            item["number"],
            match item["closed"].as_bool() {
                Some(true) => "closed",
                Some(false) => "open",
                None => "unknown",
            },
            item["title"].as_str().unwrap_or("Untitled")
        ));
    }
    for (name, field) in [
        ("Dependabot", "dependabot"),
        ("Code scanning", "codeScanning"),
        ("Secret scanning", "secretScanning"),
    ] {
        for item in value[field].as_array().into_iter().flatten() {
            rows.push(format!(
                "{name} #{} · {} · {}{}",
                item["number"],
                item["state"].as_str().unwrap_or("Unknown"),
                item["title"].as_str().unwrap_or("Untitled"),
                item["severity"]
                    .as_str()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default()
            ));
        }
    }
    for (name, field, flag) in [
        ("Projects", "projectsError", "projectsTruncated"),
        ("Dependabot", "dependabotError", "dependabotTruncated"),
        (
            "Code scanning",
            "codeScanningError",
            "codeScanningTruncated",
        ),
        (
            "Secret scanning",
            "secretScanningError",
            "secretScanningTruncated",
        ),
    ] {
        if let Some(error) = value[field].as_str() {
            notes.push(format!("{name} · {error}"));
        }
        if value[flag].as_bool() == Some(true) {
            notes.push(format!("{name} · showing first 20 only"));
        }
    }
    (rows, notes)
}

impl Remotes {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let pair = cx.new(|cx| TextInput::new(cx, "Two open PR numbers · 12 34"));
        cx.observe(&pair, |panel, _, cx| {
            if panel.visible_overlap(cx).is_none() {
                panel.overlap = None;
            }
            cx.notify();
        })
        .detach();
        let edit_issue_id = cx.new(|cx| TextInput::new(cx, "Issue number"));
        cx.observe(&edit_issue_id, |panel, _, cx| {
            panel.clear_issue_fields = [false; 3];
            panel.issue_edit_review = None;
            cx.notify();
        })
        .detach();
        Self {
            root,
            url: cx.new(|cx| TextInput::new(cx, "Repository URL")),
            folder: cx.new(|cx| TextInput::new(cx, "Clone folder")),
            author_name: cx.new(|cx| TextInput::new(cx, "Author name")),
            author_email: cx.new(|cx| TextInput::new(cx, "Email")),
            author_review: None,
            ci_review: None,
            busy: false,
            message: String::new(),
            confirmation: None,
            prs: Vec::new(),
            runs: Vec::new(),
            run_ids: Vec::new(),
            focused_failure: None,
            issues: Vec::new(),
            issue_ids: Vec::new(),
            issue_review: None,
            releases: Vec::new(),
            delivery_snapshot: None,
            deployments: Vec::new(),
            delivery_releases: Vec::new(),
            repo_offset: 0,
            repositories: Vec::new(),
            repository_snapshot: None,
            comparison_snapshot: None,
            rename_baseline: None,
            comparison_offline: false,
            clone_paths_input: cx.new(|cx| TextInput::new(cx, "Local clone paths")),
            batch_clone_input: cx.new(|cx| TextInput::new(cx, "Repositories to clone")),
            batch_clone_review: None,
            batch_fetch_review: None,
            batch_review_input: String::new(),
            batch_review_account: None,
            batch_review_parent: None,
            clone_comparison: None,
            clone_parent_input: cx.new(|cx| TextInput::new(cx, "Clone parent")),
            clone_parent_preference: None,
            repository_source: String::new(),
            fork_summary: String::new(),
            projects_security: Vec::new(),
            projects_security_errors: Vec::new(),
            projects_security_scope: String::new(),
            origin_input: cx.new(|cx| TextInput::new(cx, "Origin URL")),
            origin_review: None,
            alerts: Vec::new(),
            log: String::new(),
            log_run: None,
            inbox_error: String::new(),
            issues_error: String::new(),
            releases_error: String::new(),
            inbox_stale: false,
            account: None,
            last_status: None,
            status_stale: true,
            create_title: cx.new(|cx| TextInput::new(cx, "Title")),
            create_body: cx.new(|cx| TextInput::new(cx, "Body")),
            create_review: None,
            pair,
            overlap: None,
            action_id: cx.new(|cx| TextInput::new(cx, "Actions run ID or PR number")),
            action_body: cx.new(|cx| TextInput::new(cx, "Review comment body")),
            action_review: None,
            merge_review: None,
            edit_issue_id,
            edit_labels: cx.new(|cx| TextInput::new(cx, "Labels")),
            edit_assignee: cx.new(|cx| TextInput::new(cx, "Assignees")),
            edit_milestone: cx.new(|cx| TextInput::new(cx, "Milestone")),
            issue_edit_review: None,
            clear_issue_fields: [false; 3],
            switch_login: cx.new(|cx| TextInput::new(cx, "GitHub login")),
            switch_review: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn ci_summary(&self) -> Option<(usize, usize)> {
        let (value, at) = self.last_status.as_ref()?;
        if self.status_stale || at.elapsed() > Duration::from_secs(300) {
            return None;
        }
        let runs = value["runs"].as_array()?;
        let prs = value["pullRequests"].as_array()?;
        Some((
            runs.iter()
                .filter(|run| {
                    matches!(
                        run["conclusion"].as_str(),
                        Some("failure" | "timed_out" | "action_required")
                    )
                })
                .count(),
            prs.len(),
        ))
    }
    pub(super) fn recent_pull_requests(&self) -> Option<&[String]> {
        let (_, count) = self.ci_summary()?;
        (count.min(20) == self.prs.len()).then_some(self.prs.as_slice())
    }
    pub fn failed_checks(&self) -> Vec<(u64, String)> {
        if self.ci_summary().is_none() {
            return Vec::new();
        }
        let Some((status, _)) = &self.last_status else {
            return Vec::new();
        };
        failed_rows(status, &self.run_ids, &self.runs)
    }
    pub fn focus_failure(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .failed_checks()
            .iter()
            .any(|(current, _)| *current == id)
        {
            if self.log_run != Some(id) {
                self.log.clear();
                self.log_run = None;
            }
            if self
                .ci_review
                .as_ref()
                .is_some_and(|review| review.run_id != id)
            {
                self.ci_review = None;
            }
            self.focused_failure = Some(id);
            self.message = format!("Failed check #{id} selected from the current GitHub snapshot");
        } else {
            self.focused_failure = None;
            self.message = "CI result changed. Refresh and choose the failed check again.".into();
        }
        cx.notify();
    }
    fn clear_remote_status(&mut self) {
        self.focused_failure = None;
        self.status_stale = true;
        self.prs.clear();
        self.overlap = None;
        self.runs.clear();
        self.run_ids.clear();
        self.delivery_snapshot = None;
        self.deployments.clear();
        self.delivery_releases.clear();
    }
    fn clear_repository_context(&mut self) {
        self.clear_remote_status();
        self.last_status = None;
        self.account = None;
        self.confirmation = None;
        self.issues.clear();
        self.issue_ids.clear();
        self.releases.clear();
        self.alerts.clear();
        self.ci_review = None;
        self.log.clear();
        self.log_run = None;
        self.fork_summary.clear();
        self.projects_security.clear();
        self.projects_security_errors.clear();
        self.projects_security_scope.clear();
        self.repositories.clear();
        self.repository_snapshot = None;
        self.comparison_snapshot = None;
        self.rename_baseline = None;
        self.clone_comparison = None;
        self.clone_parent_preference = None;
        self.repository_source.clear();
        self.create_review = None;
        self.action_review = None;
        self.issue_review = None;
        self.merge_review = None;
        self.clear_issue_fields = [false; 3];
        self.switch_review = None;
        self.issue_edit_review = None;
        self.origin_review = None;
        self.inbox_stale = false;
        self.issues_error.clear();
        self.releases_error.clear();
        self.inbox_error.clear();
    }
    fn cache_path() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".kitweft/github-repos.json"))
    }
    fn clone_preference_path() -> Option<PathBuf> {
        Self::cache_path().map(|path| path.with_file_name("clone-destinations.json"))
    }
    fn selected_account(&self) -> Option<String> {
        self.comparison_snapshot
            .as_ref()
            .and_then(|v| v["account"].as_str())
            .or_else(|| self.account.as_ref().and_then(|v| v["login"].as_str()))
            .map(str::to_owned)
    }
    fn review_batch(&mut self, clone: bool, cx: &mut Context<Self>) {
        if self.busy
            || self.batch_clone_input.read(cx).is_composing()
            || self.clone_paths_input.read(cx).is_composing()
        {
            return;
        }
        let input = if clone {
            self.batch_clone_input.read(cx).value().to_owned()
        } else {
            self.clone_paths_input.read(cx).value().to_owned()
        };
        let reviewed_account = self.selected_account();
        let parent = if clone {
            Some(
                preferred_clone_parent(
                    reviewed_account.as_deref(),
                    self.clone_parent_preference.as_ref(),
                    &self.root,
                )
                .to_owned(),
            )
        } else {
            None
        };
        let reviewed_parent = parent.clone();
        self.busy = true;
        self.batch_clone_review = None;
        self.batch_fetch_review = None;
        self.message = "Reviewing ordered batch…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if let Some(parent) = parent {
                let items = input
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|url| {
                        let name = url
                            .rsplit(['/', ':'])
                            .next()
                            .unwrap_or("")
                            .trim_end_matches(".git");
                        clone_input(url, name, &parent)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                batch::review_clones(&items).map(BatchReview::Clone)
            } else {
                let roots = input
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect::<Vec<_>>();
                batch::review_fetches(&roots).map(BatchReview::Fetch)
            }
        });
        let reviewed_input = if clone {
            self.batch_clone_input.read(cx).value().to_owned()
        } else {
            self.clone_paths_input.read(cx).value().to_owned()
        };
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(BatchReview::Clone(review)) => {
                        s.message = format!(
                            "Review {} Clone destinations, then confirm",
                            review.targets.len()
                        );
                        s.batch_clone_review = Some(review);
                        s.batch_review_input = reviewed_input;
                        s.batch_review_account = reviewed_account;
                        s.batch_review_parent = reviewed_parent;
                    }
                    Ok(BatchReview::Fetch(review)) => {
                        s.message = format!(
                            "Review {} GitHub origins, then confirm",
                            review.targets.len()
                        );
                        s.batch_fetch_review = Some(review);
                        s.batch_review_input = reviewed_input;
                        s.batch_review_account = reviewed_account;
                        s.batch_review_parent = None;
                    }
                    Err(e) => s.message = e,
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn run_batch(&mut self, clone: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let input = if clone {
            self.batch_clone_input.read(cx)
        } else {
            self.clone_paths_input.read(cx)
        };
        let account = self.selected_account();
        let parent = if clone {
            Some(
                preferred_clone_parent(
                    account.as_deref(),
                    self.clone_parent_preference.as_ref(),
                    &self.root,
                )
                .to_owned(),
            )
        } else {
            None
        };
        if input.is_composing()
            || input.value() != self.batch_review_input
            || account != self.batch_review_account
            || parent != self.batch_review_parent
        {
            self.message = "Batch input changed. Review again.".into();
            self.batch_clone_review = None;
            self.batch_fetch_review = None;
            cx.notify();
            return;
        }
        let selected = if clone {
            self.batch_clone_review.take().map(BatchReview::Clone)
        } else {
            self.batch_fetch_review.take().map(BatchReview::Fetch)
        };
        let Some(selected) = selected else { return };
        self.busy = true;
        self.message = "Running explicit batch…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            match selected {
                BatchReview::Clone(review) => batch::run_clones(&review),
                BatchReview::Fetch(review) => batch::run_fetches(&review),
            }
        });
        cx.spawn(async move |this,cx|{let report=job.await;let _=this.update(cx,|s,cx|{s.busy=false;s.message=if let Some(path)=report.stopped_at{format!("{} completed · stopped at {} · {}. Inspect partial results before retrying.",report.completed.len(),path.display(),report.reason.unwrap_or_default())}else{format!("{} completed · batch finished",report.completed.len())};cx.notify()});}).detach();
    }
    fn compare_clones(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.clone_paths_input.read(cx).is_composing() {
            return;
        }
        let Some(snapshot) = self.comparison_snapshot.clone() else {
            self.message = "Read a repository list first".into();
            cx.notify();
            return;
        };
        let paths = self
            .clone_paths_input
            .read(cx)
            .value()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        self.busy = true;
        self.clone_comparison = None;
        self.message = "Inspecting selected local repository roots…".into();
        cx.notify();
        let root = self.root.clone();
        let offline = self.comparison_offline;
        let job = cx
            .background_executor()
            .spawn(async move { remote::compare_local_clones(&root, &paths, &snapshot, offline) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(value) => {
                        panel.clone_comparison = Some(value);
                        panel.message = "Local clone comparison refreshed".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_clone_parent(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.clone_parent_input.read(cx).is_composing() {
            return;
        }
        let (Some(file), Some(account)) = (Self::clone_preference_path(), self.selected_account())
        else {
            self.message = "Select an account by reading account or repository status".into();
            cx.notify();
            return;
        };
        let parent = PathBuf::from(self.clone_parent_input.read(cx).value().trim());
        self.busy = true;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            remote::save_clone_destination(&file, &account, &parent).map(|path| (account, path))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(preference) => {
                        panel.clone_parent_preference = Some(preference);
                        panel.message = "Clone parent saved for selected account".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn read_clone_parent(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(file), Some(account)) = (Self::clone_preference_path(), self.selected_account())
        else {
            self.message = "Select an account first".into();
            cx.notify();
            return;
        };
        self.busy = true;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            remote::clone_destination(&file, &account).map(|path| (account, path))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok((account, Some(path))) => {
                        panel.message = format!("Clone parent for {account} · {}", path.display());
                        panel.clone_parent_preference = Some((account, path));
                    }
                    Ok((_, None)) => {
                        panel.clone_parent_preference = None;
                        panel.message = "No saved clone parent for this account".into()
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_repositories(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(path), Some(snapshot)) = (Self::cache_path(), self.repository_snapshot.clone())
        else {
            self.message = "Refresh repositories before saving".into();
            cx.notify();
            return;
        };
        self.busy = true;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { remote::save_repository_cache(&path, &snapshot) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = result
                    .map(|_| "Repository snapshot saved locally".into())
                    .unwrap_or_else(|e| e);
                cx.notify();
            });
        })
        .detach();
    }
    fn read_repositories_offline(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(path) = Self::cache_path() else {
            self.message = "User cache directory unavailable".into();
            cx.notify();
            return;
        };
        self.busy = true;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { remote::load_repository_cache(&path) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(snapshot) => panel.show_repositories(snapshot, true, false),
                    Err(e) => panel.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn more_repositories(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(previous) = self.repository_snapshot.clone() else {
            return;
        };
        let root = self.root.clone();
        self.busy = true;
        self.message = "Loading the next repository page…".into();
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { remote::more_repositories(&root, &previous) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(snapshot) => {
                        let offset = panel.repo_offset;
                        let count = panel.repositories.len();
                        panel.show_repositories(snapshot, false, true);
                        panel.repo_offset = if panel.repositories.len() > count {
                            count
                        } else {
                            offset
                        };
                        panel.message = if panel.repositories.len() > count {
                            "Repository page loaded"
                        } else {
                            "End of repository list"
                        }
                        .into();
                    }
                    Err(e) => panel.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn show_repositories(&mut self, snapshot: Value, offline: bool, append: bool) {
        if self
            .clone_parent_preference
            .as_ref()
            .is_some_and(|(stored, _)| snapshot["account"].as_str() != Some(stored.as_str()))
        {
            self.clone_parent_preference = None;
        }
        if !append {
            self.rename_baseline = if offline {
                None
            } else {
                self.comparison_snapshot.take()
            };
        }
        let changes = self
            .rename_baseline
            .as_ref()
            .filter(|_| !offline)
            .map(|prior| remote::repository_renames(prior, &snapshot))
            .unwrap_or_default();
        self.comparison_snapshot = Some(snapshot.clone());
        self.comparison_offline = offline;
        self.clone_comparison = None;
        let account = snapshot["account"].as_str().unwrap_or("Unknown");
        let confirmed = snapshot["confirmedAt"].as_u64().unwrap_or(0);
        self.repository_source = format!(
            "{} · account {account} · confirmed Unix time {confirmed} · saved origin {}",
            if offline {
                "Offline snapshot"
            } else {
                "Live read"
            },
            snapshot["localOrigin"].as_str().unwrap_or("none")
        );
        self.repo_offset = 0;
        self.repositories = snapshot["repositories"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                (
                    item["repository"].as_str().unwrap_or("Unknown").to_owned(),
                    format!(
                        "{}{}{}",
                        repo_badges(item),
                        if item["private"].as_bool() == Some(true) {
                            " · private"
                        } else {
                            ""
                        },
                        if !offline && item["localOrigin"].as_bool() == Some(true) {
                            " · local origin"
                        } else {
                            ""
                        }
                    ),
                )
            })
            .collect();
        if !changes.is_empty() {
            let by_name = changes
                .into_iter()
                .map(|(old, new)| (new, old))
                .collect::<std::collections::HashMap<_, _>>();
            for (slug, line) in &mut self.repositories {
                if let Some(old) = by_name.get(slug.as_str()) {
                    line.push_str(&format!(" · previously {old} · local origin not modified"));
                }
            }
        }
        self.repository_snapshot = if offline { None } else { Some(snapshot) };
    }
    fn inspect_origin(&mut self, mode: u8, cx: &mut Context<Self>) {
        if self.busy || self.origin_input.read(cx).is_composing() {
            return;
        }
        let url = self.origin_input.read(cx).value().trim().to_owned();
        let change = match mode {
            0 => remote::OriginChange::Connect(url),
            1 => remote::OriginChange::Change(url),
            _ => remote::OriginChange::Disconnect,
        };
        self.busy = true;
        self.origin_review = None;
        self.message = "Reviewing origin settings…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_origin(&root, change) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.message = "Review current and proposed origin before applying".into();
                        panel.origin_review = Some(review);
                    }
                    Err(e) => panel.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn apply_origin(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.origin_review.take() else {
            return;
        };
        if let remote::OriginChange::Connect(ref url) | remote::OriginChange::Change(ref url) =
            review.change
            && self.origin_input.read(cx).value().trim() != url
        {
            self.message = "Origin input changed. Review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Updating origin…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::apply_origin(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if result.is_ok() {
                    panel.clear_repository_context();
                }
                panel.message = result
                    .map(|_| "Origin updated. Other Git settings and local files preserved".into())
                    .unwrap_or_else(|e| e);
                cx.notify();
            });
        })
        .detach();
    }

    fn review_creation(&mut self, kind: remote::CreateKind, cx: &mut Context<Self>) {
        if self.busy
            || self.create_title.read(cx).is_composing()
            || self.create_body.read(cx).is_composing()
        {
            return;
        }
        self.busy = true;
        self.create_review = None;
        self.message = "Checking GitHub target…".into();
        cx.notify();
        let root = self.root.clone();
        let title = self.create_title.read(cx).value().to_owned();
        let body = self.create_body.read(cx).value().to_owned();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_create(&root, kind, &title, &body) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.message = "Review target, account and text before creating".into();
                        panel.create_review = Some(review);
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn submit_creation(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.create_review.take() else {
            return;
        };
        if self.create_title.read(cx).value().trim() != review.title
            || self.create_body.read(cx).value() != review.body
        {
            self.message = "Text changed. Review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Creating on GitHub…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::create_reviewed(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if result.is_ok() {
                    panel.clear_remote_status();
                }
                panel.message = result.unwrap_or_else(|error| error);
                cx.notify();
            });
        })
        .detach();
    }
    fn review_remote_action(&mut self, action: remote::ReviewAction, cx: &mut Context<Self>) {
        if self.busy
            || self.action_id.read(cx).is_composing()
            || self.action_body.read(cx).is_composing()
        {
            return;
        }
        let Ok(id) = self.action_id.read(cx).value().trim().parse::<u64>() else {
            self.message = "Enter a numeric run or PR ID".into();
            cx.notify();
            return;
        };
        let body = self.action_body.read(cx).value().to_owned();
        self.busy = true;
        self.action_review = None;
        self.message = "Checking GitHub action…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_action(&root, action, id, &body) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.message = "Review action and target before submitting".into();
                        panel.action_review = Some(review);
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn submit_remote_action(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.action_review.take() else {
            return;
        };
        if self.action_id.read(cx).value().trim().parse::<u64>() != Ok(review.id)
            || self.action_body.read(cx).value() != review.body
        {
            self.message = "Action input changed. Review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Submitting reviewed action…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::apply_action(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if result.is_ok() {
                    panel.clear_remote_status();
                }
                panel.message = result.unwrap_or_else(|e| e);
                cx.notify();
            });
        })
        .detach();
    }
    fn inspect_issue(&mut self, issue: u64, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.issue_review = None;
        self.message = "Loading issue for handoff…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_issue_handoff(&root, issue) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.issue_review = Some(review);
                        panel.message = "Review issue text before preparing AI work".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn prepare_issue(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.issue_review.take() else {
            return;
        };
        self.busy = true;
        self.message = "Rechecking issue…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::confirm_issue_handoff(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(issue) => {
                        cx.emit(PrepareIssue(issue));
                        panel.message = "Handoff requested · check the workspace notice".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn inspect_merge(&mut self, method: remote::MergeMethod, cx: &mut Context<Self>) {
        if self.busy || self.action_id.read(cx).is_composing() {
            return;
        }
        let Ok(number) = self.action_id.read(cx).value().trim().parse::<u64>() else {
            self.message = "Enter a numeric PR number".into();
            cx.notify();
            return;
        };
        self.merge_review = None;
        self.busy = true;
        self.message = "Checking PR merge target…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_merge(&root, number, method) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.merge_review = Some(review);
                        panel.message = "Review PR, account, head SHA and merge method".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn submit_merge(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.merge_review.take() else {
            return;
        };
        if self.action_id.read(cx).value().trim().parse::<u64>() != Ok(review.number) {
            self.message = "PR number changed. Review merge again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Submitting reviewed merge…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::merge_reviewed(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if result.is_ok() {
                    panel.clear_remote_status();
                }
                panel.message = result.unwrap_or_else(|error| error);
                cx.notify();
            });
        })
        .detach();
    }
    fn edit_input(&self, cx: &App) -> Result<IssueEditInput, String> {
        let number = self
            .edit_issue_id
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .map_err(|_| "Enter a numeric issue number")?;
        let labels = self
            .edit_labels
            .read(cx)
            .value()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let assignee = self.edit_assignee.read(cx).value().trim();
        let assignee = (!assignee.is_empty()).then(|| assignee.to_owned());
        let milestone = self.edit_milestone.read(cx).value().trim();
        let milestone = if milestone.is_empty() {
            None
        } else {
            Some(
                milestone
                    .parse::<u64>()
                    .map_err(|_| "Enter a numeric milestone number")?,
            )
        };
        Ok((number, labels, assignee, milestone, self.clear_issue_fields))
    }
    fn inspect_issue_edit(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || [
                &self.edit_issue_id,
                &self.edit_labels,
                &self.edit_assignee,
                &self.edit_milestone,
            ]
            .iter()
            .any(|field| field.read(cx).is_composing())
        {
            return;
        }
        let (number, labels, assignee, milestone, clear) = match self.edit_input(cx) {
            Ok(input) => input,
            Err(error) => {
                self.message = error;
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.issue_edit_review = None;
        self.message = "Reviewing issue metadata…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            remote::review_issue_edit(&root, number, labels, assignee, milestone, clear)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.issue_edit_review = Some(review);
                        panel.message = "Review account, issue and proposed metadata".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn submit_issue_edit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.issue_edit_review.take() else {
            return;
        };
        if self.edit_input(cx).ok()
            != Some((
                review.number,
                review.labels.clone(),
                review.assignee.clone(),
                review.milestone,
                review.clear,
            ))
        {
            self.message = "Issue edit fields changed. Review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Applying reviewed issue edit…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::apply_issue_edit(&root, &review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if result.is_ok() {
                    panel.issues.clear();
                    panel.issue_ids.clear();
                    panel.issue_review = None;
                    panel.clear_issue_fields = [false; 3];
                }
                panel.message = result
                    .map(|_| "Issue metadata updated. Refresh inbox".into())
                    .unwrap_or_else(|error| error);
                cx.notify();
            });
        })
        .detach();
    }
    fn inspect_account_switch(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.switch_login.read(cx).is_composing() {
            return;
        }
        let login = self.switch_login.read(cx).value().trim().to_owned();
        self.busy = true;
        self.switch_review = None;
        self.message = "Checking GitHub CLI accounts…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::review_account_switch(&root, &login) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.switch_review = Some(review);
                        panel.message = "Review account switch · Git credentials may differ".into();
                    }
                    Err(error) => panel.message = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn apply_account_switch(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.switch_review.take() else {
            return;
        };
        if !self
            .switch_login
            .read(cx)
            .value()
            .trim()
            .eq_ignore_ascii_case(&review.target)
        {
            self.message = "Account input changed. Review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.message = "Switching GitHub CLI account…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { remote::switch_account_reviewed(&root, &review) });
        cx.spawn(async move |this, cx| { let result = job.await; let _ = this.update(cx, |panel, cx| {
            panel.busy = false; panel.clear_repository_context(); panel.message = result.map(|_| "GitHub CLI account switched. Git credentials may differ. Refresh account and repository views".into()).unwrap_or_else(|error| error); cx.notify();
        }); }).detach();
    }

    fn clone_repo(&mut self, cx: &mut Context<Self>) {
        if self.url.read(cx).is_composing() || self.folder.read(cx).is_composing() {
            return;
        }
        let selected = self.selected_account();
        let preferred = preferred_clone_parent(
            selected.as_deref(),
            self.clone_parent_preference.as_ref(),
            &self.root,
        );
        match clone_input(
            self.url.read(cx).value(),
            self.folder.read(cx).value(),
            preferred,
        ) {
            Ok((url, dest)) => self.perform(Operation::Clone(url, dest), cx),
            Err(error) => {
                self.message = error;
                cx.notify();
            }
        }
    }

    fn review_author(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.author_name.read(cx).is_composing()
            || self.author_email.read(cx).is_composing()
        {
            return;
        }
        let name = self.author_name.read(cx).value().trim();
        let email = self.author_email.read(cx).value().trim();
        if let Some(review) = self.author_review.take() {
            if review.identity() == (name, email) {
                self.perform(Operation::SetAuthor(review), cx);
                return;
            }
            self.message = "Identity changed. Review the new values first.".into();
        } else {
            self.confirmation = None;
            match author::review(&self.root, name, email) {
                Ok(review) => {
                    self.message.clear();
                    self.author_review = Some(review);
                }
                Err(e) => self.message = e.to_string(),
            }
        }
        cx.notify();
    }

    fn prepare_push(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.account = None;
        self.confirmation = None;
        match remote::push_target(&self.root) {
            Ok(target) => {
                self.message = format!("Review destination before pushing to {target}");
                self.confirmation = Some(target);
            }
            Err(error) => self.message = error,
        }
        cx.notify();
    }

    fn confirm_push(&mut self, cx: &mut Context<Self>) {
        let Some(expected) = self.confirmation.take() else {
            return;
        };
        if remote::push_target(&self.root).as_deref() != Ok(expected.as_str()) {
            self.message = "Push destination changed. Review it again.".into();
            cx.notify();
            return;
        }
        self.perform(Operation::Push(expected), cx);
    }

    fn inspect_ci(&mut self, id: u64, confirm: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let prior = self.ci_review.take();
        let root = self.root.clone();
        self.busy = true;
        self.message = "Checking GitHub Actions failure…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if confirm {
                let expected = prior
                    .filter(|r| r.run_id == id)
                    .ok_or("Review this failure first")?;
                remote::ci::confirm_ci(&root, &expected).map(|text| (None, Some(text)))
            } else {
                remote::ci::review_ci(&root, id).map(|r| (Some(r), None))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((review, draft)) => {
                        s.ci_review = review;
                        s.message = "Review before sending. No AI request sent.".into();
                        if let Some(text) = draft {
                            cx.emit(PrepareCi(text));
                        }
                    }
                    Err(e) => s.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn visible_overlap(&self, cx: &App) -> Option<&str> {
        let (input, report) = self.overlap.as_ref()?;
        let field = self.pair.read(cx);
        (!field.is_composing() && field.value() == input).then_some(report.as_str())
    }
    fn compare_prs(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.pair.read(cx).is_composing() {
            return;
        }
        self.overlap = None;
        let input = self.pair.read(cx).value().to_owned();
        let mut words = input.split_whitespace();
        let mut number = || {
            words
                .next()?
                .trim_start_matches('#')
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
        };
        let ids = match (number(), number(), words.next()) {
            (Some(a), Some(b), None) if a != b => [a, b],
            _ => {
                self.overlap = Some((
                    input,
                    super::locale::tr("Enter two different PR numbers").into(),
                ));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.overlap = Some((
            input.clone(),
            super::locale::tr("Comparing PR files…").into(),
        ));
        cx.notify();
        let root = self.root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { (remote::overlap::review(&root, ids), root) });
        cx.spawn(async move |this, cx| {
            let (result, root) = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if panel.root == root && panel.visible_overlap(cx).is_some() {
                    panel.overlap = Some((input, result.unwrap_or_else(|e| e)));
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn perform(&mut self, op: Operation, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.author_review = None;
        self.busy = true;
        self.confirmation = None;
        self.message = "Working…".into();
        let root = self.root.clone();
        cx.notify();
        if let Operation::RunLog(id) = &op {
            self.log.clear();
            self.log_run = Some(*id);
            if self.focused_failure != Some(*id) {
                self.focused_failure = None;
            }
        }
        let is_inbox = matches!(&op, Operation::Inbox);
        let is_status = matches!(&op, Operation::GitHub);
        let is_account = matches!(&op, Operation::Account);
        let is_delivery = matches!(&op, Operation::Delivery);
        let is_repo_list = matches!(&op, Operation::RepoList);
        let is_fork = matches!(&op, Operation::Fork);
        let is_projects_security = matches!(&op, Operation::ProjectsSecurity);
        let task = cx.background_executor().spawn(async move {
            (
                (
                    is_inbox,
                    is_status,
                    is_account,
                    is_delivery,
                    is_repo_list,
                    is_fork,
                    is_projects_security,
                ),
                match op {
                    Operation::Clone(url, dest) => {
                        remote::clone_repo(&url, &dest).map(|result| (result, None))
                    }
                    Operation::SetAuthor(review) => author::apply(&root, review)
                        .map(|()| {
                            (
                                "Repository author saved. Global Git settings unchanged.".into(),
                                None,
                            )
                        })
                        .map_err(|e| e.to_string()),
                    Operation::Fetch => remote::fetch(&root)
                        .map(|result| (format!("Fetch finished. {result}"), None)),
                    Operation::Pull => remote::pull_ff(&root)
                        .map(|result| (format!("Fast-forward pull finished. {result}"), None)),
                    Operation::Push(expected) => remote::push_reviewed(&root, &expected)
                        .map(|result| (format!("Push finished. {result}"), None)),
                    Operation::GitHub => remote::github_status(&root).map(|mut value| {
                        let repo = value["repository"].as_str().unwrap_or_default();
                        let message = match remote::trace::local_links(&root, repo) {
                            Ok((rows,skipped)) => {
                                value["localTaskLinks"] = Value::Array(rows);
                                if skipped==0 {"GitHub status refreshed".into()}else{format!("GitHub status refreshed · skipped {skipped} invalid local links")}
                            }
                            Err(_) => {
                                "GitHub status refreshed · local issue links unavailable".into()
                            }
                        };
                        (message, Some(value))
                    }),
                    Operation::Account => remote::github_account_overview(&root)
                        .map(|value| ("GitHub account refreshed".into(), Some(value))),
                    Operation::Inbox => remote::github_inbox(&root)
                        .map(|value| ("GitHub inbox refreshed".into(), Some(value))),
                    Operation::RunLog(id) => remote::github_run_log(&root, id).map(|log| {
                        (
                            format!("Actions run #{id} log loaded"),
                            Some(serde_json::json!({"log":log})),
                        )
                    }),
                    Operation::Delivery => remote::github_delivery_status(&root)
                        .map(|value| ("Delivery history refreshed".into(), Some(value))),
                    Operation::RepoList => remote::github_accessible_repositories(&root)
                        .map(|value| ("Accessible repositories refreshed".into(), Some(value))),
                    Operation::Fork => remote::github_fork_relationship(&root)
                        .map(|value| ("Fork relationship refreshed".into(), Some(value))),
                    Operation::ProjectsSecurity => {
                        remote::github_projects_security(&root).map(|value| {
                            (
                                "Projects and security summaries refreshed".into(),
                                Some(value),
                            )
                        })
                    }
                },
            )
        });
        cx.spawn(async move |this, cx| {
            let ((is_inbox, is_status, is_account, is_delivery, is_repo_list, is_fork, is_projects_security), result) = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if is_inbox {
                    panel.inbox_stale = result.is_err();
                }
                if is_status {
                    panel.status_stale = result.is_err();
                    panel.focused_failure = panel.focused_failure.filter(|_| !panel.status_stale);
                }
                if is_account && result.is_err() {
                    panel.account = None;
                }
                if is_delivery && result.is_err() {
                    panel.delivery_snapshot=None;
                    panel.deployments.clear();
                    panel.delivery_releases.clear();
                }
                if is_repo_list && result.is_err() {
                    if let Some(previous)=panel.comparison_snapshot.clone(){
                        panel.show_repositories(previous,true,false);
                    }else{panel.repositories.clear();panel.repository_snapshot=None;panel.repository_source="Repository refresh failed".into();}
                }
                if is_fork && result.is_err() { panel.fork_summary.clear(); }
                if is_projects_security && result.is_err() { panel.projects_security.clear(); panel.projects_security_errors.clear(); panel.projects_security_scope.clear(); }
                match result {
                    Ok((message, data)) => {
                        panel.message = message;
                        if let Some(value) = data {
                            if value.get("pullRequests").is_some() {
                                panel.last_status = Some((value.clone(), Instant::now()));
                                panel.prs = summaries(&value, "pullRequests");
                                panel.runs = summaries(&value, "runs");
                                panel.run_ids = value["runs"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .take(20)
                                    .map(|v| v["databaseId"].as_u64().filter(|id| *id > 0))
                                    .collect();
                                panel.log.clear();
                                panel.log_run = None;
                                if let Some(id)=panel.focused_failure && !panel.failed_checks().iter().any(|(current,_)|*current==id){panel.focused_failure = None;}
                            }
                            if value.get("issues").is_some() {
                                panel.issues = inbox_items(&value, "issues");
                                panel.issue_ids = value["issues"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .take(20)
                                    .map(|issue| issue["number"].as_u64())
                                    .collect();
                                panel.releases = inbox_items(&value, "releases");
                                panel.alerts = inbox_items(&value, "notifications");
                                panel.inbox_error = value["notificationsError"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned();
                                panel.issues_error =
                                    value["issuesError"].as_str().unwrap_or_default().to_owned();
                                panel.releases_error = value["releasesError"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned();
                            }
                            if let Some(log) = value["log"].as_str() {
                                panel.log = log_preview(log);
                            }
                            if let Some(deployments) = value["deployments"].as_array() {
                                panel.delivery_snapshot=Some(value.clone());
                                panel.deployments = deployments.iter().map(|item| format!(
                                    "{} · {} · commit {} · {}",
                                    item["environment"].as_str().unwrap_or("Unknown environment"),
                                    item["status"].as_str().unwrap_or("Status unknown"),
                                    item["sha"].as_str().unwrap_or("Unknown SHA"),
                                    item["createdAt"].as_str().unwrap_or("Unknown time"))).collect();
                                panel.delivery_releases = value["releases"].as_array().into_iter().flatten().map(|item| format!(
                                    "{} · target label {} · published {} · exact commit unknown",
                                    item["tag"].as_str().unwrap_or("Unknown tag"),
                                    item["targetLabel"].as_str().unwrap_or("Unknown"),
                                    item["publishedAt"].as_str().unwrap_or("Unknown"))).collect();
                            }
                            if value.get("repositories").is_some() { panel.show_repositories(value.clone(), false,false); }
                            if value.get("fork").is_some() {
                                panel.fork_summary = format!("{} · fork {} · parent {} · source {}",
                                    value["repository"].as_str().unwrap_or("Unknown"),
                                    value["fork"].as_bool().unwrap_or(false),
                                    value["parent"].as_str().unwrap_or("Unknown"),
                                    value["source"].as_str().unwrap_or("Unknown"));
                            }
                            if value.get("projectOwner").is_some() {
                                panel.projects_security_scope = format!("Account {} · repository {} · owner Projects {} (owner level)",
                                    value["account"].as_str().unwrap_or("Unknown"), value["repository"].as_str().unwrap_or("Unknown"), value["projectOwner"].as_str().unwrap_or("Unknown"));
                                (panel.projects_security, panel.projects_security_errors) = security_rows(&value);
                            }
                            if value.get("login").is_some() {
                                if panel.clone_parent_preference.as_ref().is_some_and(|(stored, _)| value["login"].as_str() != Some(stored.as_str())) {
                                    panel.clone_parent_preference = None;
                                }
                                panel.account = Some(value);
                            }
                        }
                    }
                    Err(error) => {
                        panel.message=error;
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Remotes {
    pub(super) fn fixture_pair(&mut self, step: usize, cx: &mut Context<Self>) {
        let set = |s: &mut Self, text: &str, cx: &mut Context<Self>| {
            s.pair.update(cx, |f, cx| f.set(text.into(), cx))
        };
        match step {
            0 => {
                set(self, "11 11", cx);
                self.compare_prs(cx);
                assert!(!self.busy && self.visible_overlap(cx).is_some());
                set(self, "#11 12", cx);
                self.compare_prs(cx);
            }
            1 => {
                let report = self.visible_overlap(cx).unwrap();
                assert!(report.ends_with("공통.rs"), "{report}");
                set(self, "11 13", cx);
                assert!(self.visible_overlap(cx).is_none());
                self.compare_prs(cx);
            }
            2 => {
                let report = self.visible_overlap(cx).unwrap();
                assert!(report.contains("Expected an open PR"), "{report}");
                set(self, "11 12", cx);
                self.compare_prs(cx);
                set(self, "11 14", cx);
            }
            _ => assert!(!self.busy && self.visible_overlap(cx).is_none()),
        }
    }
    pub(super) fn fixture_ci(&mut self, step: u8) {
        match step {
            0 => {
                self.status_stale = false;
                self.last_status = Some((
                    serde_json::json!({"runs":[{"databaseId":41,"conclusion":"success"},{"databaseId":42,"conclusion":"failure"}],"pullRequests":[{"number":27,"title":"fixture change","headRefName":"demo"}]}),
                    Instant::now(),
                ));
                self.prs = summaries(&self.last_status.as_ref().unwrap().0, "pullRequests");
                assert!(self.recent_pull_requests().unwrap()[0].contains("#27"));
                self.run_ids = vec![Some(41), Some(42)];
                self.runs = vec!["build".into(), "tests".into()];
                self.log_run = Some(41);
                self.log = "old run".into();
                assert_eq!(self.failed_checks(), vec![(42, "tests".into())]);
            }
            1 => {
                assert_eq!(self.focused_failure, Some(42));
                assert!(self.log.is_empty());
                self.last_status.as_mut().unwrap().1 = Instant::now() - Duration::from_secs(301);
                assert!(self.failed_checks().is_empty());
                assert!(self.recent_pull_requests().is_none());
            }
            2 => assert!(self.focused_failure.is_none()),
            _ => unreachable!(),
        }
    }
}
impl Render for Remotes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_repo = self.root.join(".git").exists();
        let selected = self.selected_account();
        let clone_parent = preferred_clone_parent(
            selected.as_deref(),
            self.clone_parent_preference.as_ref(),
            &self.root,
        )
        .display()
        .to_string();
        let mut page = div()
            .id("remote-panel")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .bg(rgb(0x11161c))
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Git remotes")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.root.display().to_string()),
            );
        if !self.message.is_empty() {
            page = page.child(div().text_sm().child(self.message.clone()));
        }
        if is_repo
            && let Some(id) = self.focused_failure
            && let Some((_, label)) = self
                .failed_checks()
                .into_iter()
                .find(|(current, _)| *current == id)
        {
            let links = self
                .run_ids
                .iter()
                .position(|run| *run == Some(id))
                .and_then(|index| {
                    self.last_status.as_ref().map(|(status, _)| {
                        run_links(status, index, self.delivery_snapshot.as_ref())
                    })
                })
                .unwrap_or_default();
            page = page.child(
                div()
                    .id(("focused-ci", id as usize))
                    .border_t_1()
                    .border_color(rgb(MINT))
                    .p_2()
                    .child(format!("Selected failed check #{id} · {label}"))
                    .when(self.log_run == Some(id) && !self.log.is_empty(), |d| {
                        d.child(
                            div()
                                .id("focused-run-log")
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .font_family("Menlo")
                                .text_sm()
                                .child(self.log.clone()),
                        )
                    })
                    .child(links)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(button("Logs").on_click(cx.listener(move |s, _, _, cx| {
                                if s.failed_checks().iter().any(|(current, _)| *current == id) {
                                    s.perform(Operation::RunLog(id), cx);
                                }
                            })))
                            .child(button("Review CI failure").on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if s.failed_checks().iter().any(|(current, _)| *current == id) {
                                        s.inspect_ci(id, false, cx);
                                    }
                                },
                            ))),
                    ),
            );
        }
        page = page.child(
            div()
                .border_1()
                .border_color(rgb(EDGE))
                .rounded_md()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child(super::locale::tr("Clone into a new folder")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("Clone parent · {clone_parent}")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(super::locale::tr("HTTPS or GitHub SSH URL")),
                )
                .child(div().h(px(28.)).bg(rgb(0x17222e)).child(self.url.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(super::locale::tr(
                            "New folder name inside the displayed clone parent or workspace",
                        )),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.folder.clone()),
                )
                .when(!self.busy, |d| {
                    d.child(button("Clone").on_click(cx.listener(|s, _, _, cx| s.clone_repo(cx))))
                }),
        );
        if is_repo {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_sm()
                    .child(super::locale::tr(
                        "Commit author · repository and linked worktrees",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(super::locale::tr("Name"))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(28.))
                                    .bg(rgb(0x17222e))
                                    .child(self.author_name.clone()),
                            )
                            .child(super::locale::tr("Email"))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(28.))
                                    .bg(rgb(0x17222e))
                                    .child(self.author_email.clone()),
                            ),
                    )
                    .when_some(self.author_review.as_ref(), |d, review| {
                        let (name, email) = review.identity();
                        d.child(format!(
                            "Save {name} <{email}> for future commits in this repository?"
                        ))
                        .child(button("Cancel author change").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.author_review = None;
                                s.message.clear();
                                cx.notify();
                            },
                        )))
                    })
                    .when(!self.busy, |d| {
                        d.child(
                            button(if self.author_review.is_some() {
                                "Confirm author"
                            } else {
                                "Review author"
                            })
                            .on_click(cx.listener(|s, _, _, cx| s.review_author(cx))),
                        )
                    }),
            );
            page =
                page.child(
                    div()
                        .flex()
                        .gap_2()
                        .when(!self.busy, |d| {
                            d.child(button("Fetch").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Fetch, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Pull fast-forward").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Pull, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(
                                button("Review push")
                                    .on_click(cx.listener(|s, _, _, cx| s.prepare_push(cx))),
                            )
                        })
                        .when(self.confirmation.is_some() && !self.busy, |d| {
                            d.child(
                                button("Confirm push")
                                    .on_click(cx.listener(|s, _, _, cx| s.confirm_push(cx))),
                            )
                        })
                        .when(!self.busy, |d| {
                            d.child(button("GitHub PR / CI").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::GitHub, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Account / organizations").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Account, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Deployments / releases").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Delivery, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Accessible repositories").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::RepoList, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Fork relationship").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Fork, cx)),
                            ))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Projects / security alerts").on_click(cx.listener(
                                |s, _, _, cx| s.perform(Operation::ProjectsSecurity, cx),
                            )))
                        })
                        .when(!self.busy, |d| {
                            d.child(button("Issues / Releases / Inbox").on_click(
                                cx.listener(|s, _, _, cx| s.perform(Operation::Inbox, cx)),
                            ))
                        }),
                );
            if let Some(account) = &self.account {
                let login = account["login"].as_str().unwrap_or("Unknown");
                let owner = account["repository"].as_str().unwrap_or("Unknown");
                let organizations = account["organizations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                page = page.child(div().text_sm().child(format!(
                    "Authenticated {login} · Repository {owner} · Organizations {organizations}"
                )));
                if !account["ownerMatchesAccount"].as_bool().unwrap_or(false)
                    && !account["ownerMatchesOrganization"]
                        .as_bool()
                        .unwrap_or(false)
                {
                    page = page.child(div().text_color(rgb(0xffad97)).child(super::locale::tr("Repository owner differs from this account and its listed organizations. Check access before writing.")));
                }
            }
            page = page
                .child(div().text_sm().child(super::locale::tr(
                    "Switch existing GitHub CLI account · login",
                )))
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.switch_login.clone()),
                )
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                    "Git credentials for fetch/push may differ from the active GitHub CLI account.",
                )));
            if !self.busy {
                page = page.child(
                    button("Review account switch")
                        .on_click(cx.listener(|s, _, _, cx| s.inspect_account_switch(cx))),
                );
            }
            if let Some(review) = &self.switch_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "github.com · repository {} · current {} · target {}",
                            review.repository, review.current, review.target
                        ))
                        .child(format!(
                            "Stored GitHub CLI logins {}",
                            review.accounts.join(", ")
                        )),
                );
                if !self.busy {
                    page = page.child(
                        button("Confirm GitHub CLI account switch")
                            .on_click(cx.listener(|s, _, _, cx| s.apply_account_switch(cx))),
                    );
                }
            }
            page = page
                .child(
                    div()
                        .text_sm()
                        .child(super::locale::tr("GitHub origin URL · HTTPS or SSH")),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.origin_input.clone()),
                );
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Review connect origin")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_origin(0, cx))),
                        )
                        .child(
                            button("Review change origin")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_origin(1, cx))),
                        )
                        .child(
                            button("Review disconnect origin")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_origin(2, cx))),
                        ),
                );
            }
            if let Some(review) = &self.origin_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "Origin {:?} · current {}",
                            review.change,
                            review.current.as_deref().unwrap_or("none")
                        )),
                );
                if !self.busy {
                    page = page.child(
                        button("Apply reviewed origin")
                            .on_click(cx.listener(|s, _, _, cx| s.apply_origin(cx))),
                    );
                }
            }
            if !self.fork_summary.is_empty() {
                page = page.child(div().text_sm().child(self.fork_summary.clone()));
            }
            if !self.projects_security_scope.is_empty() {
                page = page.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(self.projects_security_scope.clone()),
                );
                for item in &self.projects_security {
                    page = page.child(div().text_sm().child(item.clone()));
                }
                for error in &self.projects_security_errors {
                    page = page.child(div().text_color(rgb(0xffad97)).child(error.clone()));
                }
            }
            if !self.busy {
                page =
                    page.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("Save repo list locally")
                                    .on_click(cx.listener(|s, _, _, cx| s.save_repositories(cx))),
                            )
                            .child(button("Read saved list offline").on_click(
                                cx.listener(|s, _, _, cx| s.read_repositories_offline(cx)),
                            )),
                    );
            }
            if !self.repository_source.is_empty() {
                page = page.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(self.repository_source.clone()),
                );
                let count = self.repositories.len();
                let end = (self.repo_offset + 100).min(count);
                let can_load = self
                    .repository_snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot["nextPage"].is_u64());
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(format!(
                            "{}–{end} / {count} loaded",
                            if count == 0 { 0 } else { self.repo_offset + 1 }
                        ))
                        .when(!self.busy && self.repo_offset > 0, |d| {
                            d.child(button("Previous page").on_click(cx.listener(|s, _, _, cx| {
                                s.repo_offset = s.repo_offset.saturating_sub(100);
                                cx.notify();
                            })))
                        })
                        .when(!self.busy && end < count, |d| {
                            d.child(button("Next page").on_click(cx.listener(|s, _, _, cx| {
                                if s.repo_offset + 100 < s.repositories.len() {
                                    s.repo_offset += 100;
                                }
                                cx.notify();
                            })))
                        })
                        .when(!self.busy && end == count && can_load, |d| {
                            d.child(
                                button("Load more repositories")
                                    .on_click(cx.listener(|s, _, _, cx| s.more_repositories(cx))),
                            )
                        }),
                );
                for (slug, badges) in self.repositories.iter().skip(self.repo_offset).take(100) {
                    let mut label = format!("{slug}{badges}");
                    if let Some(clones) = self
                        .clone_comparison
                        .as_ref()
                        .and_then(|v| v["clones"].as_array())
                    {
                        let found = clones.iter().any(|c| {
                            c["repository"]
                                .as_str()
                                .is_some_and(|r| r.eq_ignore_ascii_case(slug))
                        });
                        label.push_str(if found {
                            " · linked to selection"
                        } else {
                            " · no match in selection"
                        });
                    }
                    page = page.child(div().text_sm().child(label));
                }
            }
            page = page.child(div().text_sm().child(super::locale::tr("Trusted local clones · one absolute path per line. Git status may run configured filters. Tracking counts use local refs.")))
                .child(div().h(px(72.)).bg(rgb(0x17222e)).child(self.clone_paths_input.clone()));
            if !self.busy {
                page = page.child(
                    button("Compare selected local clones")
                        .on_click(cx.listener(|s, _, _, cx| s.compare_clones(cx))),
                );
            }
            page = page
                .child(super::locale::tr(
                    "Batch Clone · one GitHub URL per line · selected clone parent is used",
                ))
                .child(
                    div()
                        .h(px(72.))
                        .bg(rgb(0x17222e))
                        .child(self.batch_clone_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Review batch Clone")
                                .on_click(cx.listener(|s, _, _, cx| s.review_batch(true, cx))),
                        )
                        .child(
                            button("Review batch Fetch paths")
                                .on_click(cx.listener(|s, _, _, cx| s.review_batch(false, cx))),
                        ),
                );
            if let Some(review) = &self.batch_clone_review {
                for target in &review.targets {
                    page = page.child(format!(
                        "Clone {} → {}",
                        target.origin,
                        target.destination.display()
                    ));
                }
                page = page.child(
                    button("Confirm batch Clone")
                        .on_click(cx.listener(|s, _, _, cx| s.run_batch(true, cx))),
                );
            }
            if let Some(review) = &self.batch_fetch_review {
                for target in &review.targets {
                    page = page.child(format!(
                        "Fetch {} · {} · {}",
                        target.root.display(),
                        target.origin,
                        target.head
                    ));
                }
                page = page.child(
                    button("Confirm batch Fetch")
                        .on_click(cx.listener(|s, _, _, cx| s.run_batch(false, cx))),
                );
            }
            if let Some(comparison) = &self.clone_comparison {
                page = page.child(div().text_color(rgb(MUTED)).child(format!("Snapshot account {} · offline {} · stored origin {} · current origin {} · changed {}",
                    comparison["account"].as_str().unwrap_or("Unknown"), comparison["offline"].as_bool().unwrap_or(false),
                    comparison["storedOrigin"].as_str().unwrap_or("None"), comparison["currentOrigin"].as_str().unwrap_or("None"),
                    comparison["originChanged"].as_bool().unwrap_or(false))));
                for item in comparison["clones"].as_array().into_iter().flatten() {
                    page = page.child(div().text_sm().child(format!(
                            "{} · {}{} · group {} · linked worktree {} · {}\n{}",
                            item["path"].as_str().unwrap_or("Unknown"),
                            item["repository"]
                                .as_str()
                                .unwrap_or(if item["localOnly"] == true {
                                    "Local only"
                                } else {
                                    "No recognized GitHub origin"
                                }),
                            repo_badges(item),
                            item["cloneGroup"],
                            item["linkedWorktree"],
                            if item["listedForSnapshotAccount"] == true {
                                "In account snapshot"
                            } else {
                                "Not in loaded pages"
                            },
                            clone_summary(item)
                        )));
                }
            }
            page = page
                .child(div().text_sm().child(super::locale::tr(
                    "Preferred clone parent for selected account · existing absolute directory",
                )))
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.clone_parent_input.clone()),
                );
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Save clone parent for account")
                                .on_click(cx.listener(|s, _, _, cx| s.save_clone_parent(cx))),
                        )
                        .child(
                            button("Load clone parent for account")
                                .on_click(cx.listener(|s, _, _, cx| s.read_clone_parent(cx))),
                        ),
                );
            }
            if let Some((account, path)) = &self.clone_parent_preference {
                page = page.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("Clone parent · {account} · {}", path.display())),
                );
            }
            page = page
                .child(
                    div()
                        .text_sm()
                        .child(super::locale::tr("Create Issue or PR · title")),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.create_title.clone()),
                )
                .child(div().text_sm().child(super::locale::tr("Body")))
                .child(
                    div()
                        .h(px(96.))
                        .bg(rgb(0x17222e))
                        .child(self.create_body.clone()),
                );
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("Review Issue").on_click(cx.listener(|s, _, _, cx| {
                            s.review_creation(remote::CreateKind::Issue, cx)
                        })))
                        .child(button("Review PR").on_click(cx.listener(|s, _, _, cx| {
                            s.review_creation(remote::CreateKind::PullRequest, cx)
                        }))),
                );
            }
            if let Some(review) = &self.create_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "{:?} · {} · account {}",
                            review.kind, review.repository, review.login
                        ))
                        .child(format!(
                            "Branch {} · commit {} · base {}",
                            review.branch, review.head, review.base
                        ))
                        .child(format!("Title {}", review.title))
                        .child(review.body.clone()),
                );
                if !self.busy {
                    page = page.child(
                        button("Create reviewed item")
                            .on_click(cx.listener(|s, _, _, cx| s.submit_creation(cx))),
                    );
                }
            }
            page = page
                .child(div().text_sm().child(super::locale::tr("Edit issue · number, replacement labels (one per line), replacement assignee, milestone number · blank fields stay unchanged")))
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.edit_issue_id.clone()),
                )
                .child(
                    div()
                        .h(px(72.))
                        .bg(rgb(0x17222e))
                        .child(self.edit_labels.clone()),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.edit_assignee.clone()),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.edit_milestone.clone()),
                );
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button(if self.clear_issue_fields[0] {
                                "Clear labels selected"
                            } else {
                                "Select clear labels"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.clear_issue_fields[0] = !s.clear_issue_fields[0];
                                s.issue_edit_review = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            button(if self.clear_issue_fields[1] {
                                "Clear assignees selected"
                            } else {
                                "Select clear assignees"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.clear_issue_fields[1] = !s.clear_issue_fields[1];
                                s.issue_edit_review = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            button(if self.clear_issue_fields[2] {
                                "Clear milestone selected"
                            } else {
                                "Select clear milestone"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.clear_issue_fields[2] = !s.clear_issue_fields[2];
                                s.issue_edit_review = None;
                                cx.notify();
                            })),
                        ),
                );
            }
            if !self.busy {
                page = page.child(
                    button("Review issue metadata edit")
                        .on_click(cx.listener(|s, _, _, cx| s.inspect_issue_edit(cx))),
                );
            }
            if let Some(review) = &self.issue_edit_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "{} · issue #{} · {} · account {}",
                            review.repository, review.number, review.title, review.account
                        ))
                        .child(format!(
                            "Labels {:?} · assignee {:?} · milestone {:?} · clear {:?} · blank means unchanged",
                            review.labels, review.assignee, review.milestone, review.clear
                        ))
                        .child(format!("Current metadata {}", review.current)),
                );
                if !self.busy {
                    page = page.child(
                        button(if review.clear.iter().any(|v| *v) {
                            "Confirm clearing reviewed issue fields"
                        } else {
                            "Apply reviewed issue edit"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.submit_issue_edit(cx))),
                    );
                }
            }
            if let Some(target) = &self.confirmation {
                page = page.child(
                    div()
                        .text_color(rgb(MINT))
                        .child(format!("Push destination  {target}")),
                );
            }
            page = page
                .child(
                    div()
                        .text_sm()
                        .child(super::locale::tr("Actions run ID or PR number")),
                )
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.action_id.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .child(super::locale::tr("Review comment body")),
                )
                .child(
                    div()
                        .h(px(80.))
                        .bg(rgb(0x17222e))
                        .child(self.action_body.clone()),
                );
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("Review rerun").on_click(cx.listener(|s, _, _, cx| {
                            s.review_remote_action(remote::ReviewAction::Rerun, cx)
                        })))
                        .child(button("Review cancel").on_click(cx.listener(|s, _, _, cx| {
                            s.review_remote_action(remote::ReviewAction::Cancel, cx)
                        })))
                        .child(
                            button("Review PR comment").on_click(cx.listener(|s, _, _, cx| {
                                s.review_remote_action(remote::ReviewAction::Comment, cx)
                            })),
                        ),
                );
            }
            if let Some(review) = &self.action_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "{:?} · {} · account {} · #{}",
                            review.action, review.repository, review.login, review.id
                        ))
                        .child(format!(
                            "Target state {}",
                            review.observed["status"]
                                .as_str()
                                .or_else(|| review.observed["state"].as_str())
                                .unwrap_or("Unknown")
                        ))
                        .child(review.body.clone()),
                );
                if !self.busy {
                    page = page.child(
                        button("Submit reviewed action")
                            .on_click(cx.listener(|s, _, _, cx| s.submit_remote_action(cx))),
                    );
                }
            }
            if !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("Review merge commit").on_click(cx.listener(
                            |s, _, _, cx| s.inspect_merge(remote::MergeMethod::Merge, cx),
                        )))
                        .child(button("Review squash merge").on_click(cx.listener(
                            |s, _, _, cx| s.inspect_merge(remote::MergeMethod::Squash, cx),
                        )))
                        .child(button("Review rebase merge").on_click(cx.listener(
                            |s, _, _, cx| s.inspect_merge(remote::MergeMethod::Rebase, cx),
                        ))),
                );
            }
            if let Some(review) = &self.merge_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "PR #{} · {} · {}",
                            review.number, review.repository, review.title
                        ))
                        .child(format!(
                            "Account {} · base {} · head {} · method {:?}",
                            review.account, review.base, review.head_sha, review.method
                        ))
                        .child(super::locale::tr(
                            "Merge confirmation only. Deployment status remains unknown.",
                        )),
                );
                if !self.busy {
                    page = page.child(
                        button("Merge reviewed PR")
                            .on_click(cx.listener(|s, _, _, cx| s.submit_merge(cx))),
                    );
                }
            }
            if let Some((status, at)) = &self.last_status
                && let Some(rows) = status["localTaskLinks"]
                    .as_array()
                    .filter(|r| !r.is_empty())
            {
                page = page.child(div().text_color(rgb(MINT)).child(format!(
                    "Local task links · latest {} of {} · snapshot {}s ago{}",
                    rows.len().min(20),
                    rows.len(),
                    at.elapsed().as_secs(),
                    if self.status_stale { " · stale" } else { "" }
                )));
                for link in rows.iter().take(20) {
                    if let Some(summary) =
                        task_summary(link, status, self.delivery_snapshot.as_ref())
                    {
                        page = page.child(div().text_sm().child(summary));
                    }
                }
            }
            page = page.child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(super::locale::tr("Open pull requests")),
            );
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(super::locale::tr("Two open PR numbers · 12 34"))
                    .child(
                        div()
                            .flex_1()
                            .h(px(30.))
                            .bg(rgb(0x17222e))
                            .child(self.pair.clone()),
                    )
                    .when(!self.busy, |d| {
                        d.child(
                            button("Compare PR files")
                                .on_click(cx.listener(|s, _, _, cx| s.compare_prs(cx))),
                        )
                    }),
            );
            if let Some(report) = self.visible_overlap(cx) {
                page = page.child(div().text_sm().child(report.to_string()));
            }
            for item in &self.prs {
                page = page.child(div().text_sm().child(item.clone()));
            }
            page = page.child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(super::locale::tr("Recent checks")),
            );
            for (index, item) in self.runs.iter().enumerate() {
                let id = self.run_ids.get(index).copied().flatten();
                page =
                    page.child(
                        div()
                            .id(("run", index))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(item.clone()))
                            .when_some(id, |d, id| {
                                d.child(button("Logs").on_click(cx.listener(move |s, _, _, cx| {
                                    s.perform(Operation::RunLog(id), cx)
                                })))
                                .child(
                                    button("Review CI failure").on_click(
                                        cx.listener(move |s, _, _, cx| s.inspect_ci(id, false, cx)),
                                    ),
                                )
                            }),
                    );
                if let Some((status, _)) = &self.last_status {
                    page = page.child(div().text_xs().text_color(rgb(MUTED)).child(run_links(
                        status,
                        index,
                        self.delivery_snapshot.as_ref(),
                    )));
                }
            }
            if let Some(review) = &self.ci_review {
                let id = review.run_id;
                page = page.child(div().child(remote::ci::draft(review))).child(
                    button("Prepare CI draft")
                        .on_click(cx.listener(move |s, _, _, cx| s.inspect_ci(id, true, cx))),
                );
            }
            if !self.log.is_empty() && self.log_run != self.focused_failure {
                page = page.child(
                    div()
                        .id("run-log")
                        .child(format!("Actions #{}", self.log_run.unwrap_or_default()))
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .font_family("Menlo")
                        .text_sm()
                        .child(self.log.clone()),
                );
            }
            if self.inbox_stale {
                page = page.child(div().text_color(rgb(0xffad97)).child(super::locale::tr(
                    "Inbox refresh failed. Showing previous results.",
                )));
            }
            if !self.issues_error.is_empty() {
                page = page.child(
                    div()
                        .text_color(rgb(0xffad97))
                        .child(format!("Issues unavailable · {}", self.issues_error)),
                );
            }
            if !self.releases_error.is_empty() {
                page = page.child(
                    div()
                        .text_color(rgb(0xffad97))
                        .child(format!("Releases unavailable · {}", self.releases_error)),
                );
            }
            if !self.inbox_error.is_empty() {
                page = page.child(
                    div()
                        .text_color(rgb(0xffad97))
                        .child(format!("Notifications unavailable · {}", self.inbox_error)),
                );
            }
            page = page.child(
                div()
                    .mt_3()
                    .text_color(rgb(MUTED))
                    .child(super::locale::tr("Open issues")),
            );
            for (index, item) in self.issues.iter().enumerate() {
                let id = self.issue_ids.get(index).copied().flatten();
                page = page.child(div().flex().gap_2().child(item.clone()).when_some(
                    id,
                    |d, id| {
                        d.child(
                            button("Prepare AI work")
                                .on_click(cx.listener(move |s, _, _, cx| s.inspect_issue(id, cx))),
                        )
                    },
                ));
            }
            if let Some(issue) = &self.issue_review {
                page = page.child(
                    div()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "{} · #{} · account {} · HEAD {}",
                            issue.repository, issue.issue, issue.account, issue.head
                        ))
                        .child(issue.title.clone())
                        .child(issue.body.clone()),
                );
                if !self.busy {
                    page = page.child(
                        button("Confirm issue handoff")
                            .on_click(cx.listener(|s, _, _, cx| s.prepare_issue(cx))),
                    );
                }
            }
            for (title, items) in [
                ("Releases", &self.releases),
                ("Notifications", &self.alerts),
                ("Deployments by exact commit", &self.deployments),
                (
                    "Release labels (commit unverified)",
                    &self.delivery_releases,
                ),
            ] {
                page = page.child(div().mt_3().text_color(rgb(MUTED)).child(title));
                for item in items {
                    page = page.child(div().text_sm().child(item.clone()));
                }
            }
        }
        page
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failed_rows_require_matching_ids_and_an_explicit_failure() {
        let status = serde_json::json!({"runs":[
            {"databaseId":2,"conclusion":"failure"},
            {"databaseId":3,"conclusion":"success"},
            {"databaseId":2,"conclusion":"timed_out"},
            {"databaseId":4,"conclusion":"action_required"}
        ]});
        let ids = [Some(2), Some(3), Some(2), None];
        let labels = [
            "failed".into(),
            "passed".into(),
            "duplicate".into(),
            "stale".into(),
        ];
        assert_eq!(
            super::failed_rows(&status, &ids, &labels),
            vec![(2, "failed".into())]
        );
        assert!(super::failed_rows(&status, &[Some(9)], &labels).is_empty());
    }

    #[::core::prelude::v1::test]
    fn clone_flags_do_not_invent_tracking_or_archive_state() {
        let item = serde_json::json!({"status":{"branch":"local","changed":2,"conflicts":1},"archived":true,"fork":true});
        assert_eq!(super::repo_badges(&item), " · archived · fork");
        assert_eq!(
            super::clone_summary(&item),
            "local · No upstream · 2 changed · 1 conflicts"
        );
        assert_eq!(
            super::clone_summary(&serde_json::Value::Null),
            "Local status unavailable"
        );
        assert_eq!(super::repo_badges(&serde_json::Value::Null), "");
    }

    #[::core::prelude::v1::test]
    fn projects_and_alerts_show_distinct_states_and_partial_limits() {
        use super::security_rows;
        let value = serde_json::json!({"projects":[{"number":3,"title":"Roadmap","closed":true}],"projectsTruncated":true,
            "dependabot":[{"number":4,"state":"open","title":"Update","severity":"high"}],
            "codeScanningError":"Not configured or unavailable (404)"});
        let (rows, notes) = security_rows(&value);
        assert!(rows.contains(&"Owner Project #3 · closed · Roadmap".to_owned()));
        assert!(rows.contains(&"Dependabot #4 · open · Update · high".to_owned()));
        assert!(notes.iter().any(|s| s.contains("first 20")));
        assert!(notes.iter().any(|s| s.contains("404")));
    }

    #[::core::prelude::v1::test]
    fn clone_parent_never_uses_another_accounts_preference() {
        use super::preferred_clone_parent;
        use std::path::{Path, PathBuf};
        let fallback = Path::new("/workspace");
        let pref = ("alice".to_owned(), PathBuf::from("/alice-clones"));
        assert_eq!(
            preferred_clone_parent(Some("bob"), Some(&pref), fallback),
            fallback
        );
        assert_eq!(
            preferred_clone_parent(Some("alice"), Some(&pref), fallback),
            pref.1.as_path()
        );
    }

    #[::core::prelude::v1::test]
    fn inbox_fixture_formats_without_missing_fields() {
        use super::{inbox_items, log_preview};
        let data = serde_json::json!({"issues":[{"number":12,"title":"Bug"}],"releases":[{"tagName":"v1","name":"One"}],"notifications":[{"subject":{"type":"Issue","title":"Review"}}]});
        assert_eq!(inbox_items(&data, "issues"), ["#12  Bug"]);
        assert_eq!(inbox_items(&data, "releases"), ["v1  One"]);
        assert_eq!(inbox_items(&data, "notifications"), ["Issue  Review"]);
        assert!(
            log_preview(&"x".repeat(200_000))
                .ends_with("[Display truncated after 100,000 characters]")
        );
    }
    #[::core::prelude::v1::test]
    fn rejects_credential_urls_and_path_escape() {
        use super::clone_input;
        let root = std::env::temp_dir();
        assert!(clone_input("https://secret@github.com/a/b.git", "new", &root).is_err());
        assert!(clone_input("ext::sh -c command", "new", &root).is_err());
        assert!(clone_input("https://github.com/a/b.git", "../outside", &root).is_err());
        assert!(clone_input("git@github.com:a/b.git", "new", &root).is_ok());
    }
}
