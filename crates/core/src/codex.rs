//! One app-server connection per explicitly opened workspace. Never replay a turn.
use crate::{
    codex_transport::Transport,
    usage::{Decision, RequestKind},
};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    instance: u64,
    kind: RequestKind,
    id: Value,
    pub command: String,
    pub directory: PathBuf,
    pub reason: String,
}

impl Approval {
    /// Ephemeral UI identity; the provider request ID may recur in a later session.
    pub fn instance(&self) -> u64 {
        self.instance
    }
}

pub struct Client {
    actor: crate::policy::Actor,
    project: Option<i64>,
    pub(crate) run: Option<i64>,
    pub(crate) last_tokens: Option<u64>,
    usage_start: Option<u64>,
    editing: bool,
    pub approval: Option<Approval>,
    approvals: std::collections::VecDeque<Approval>,
    patches: std::collections::BTreeMap<String, String>,
    transport: Transport,
    // Keep the lease until the app-server transport has shut down.
    edit_lease: Option<crate::worktrees::EditLease>,
    root: PathBuf,
    pub sessions: Vec<Session>,
    session_page: Option<(String, String)>,
    pub messages: Vec<String>,
    pub status: String,
    limits: Option<AccountLimits>,
    pub tokens: Option<u64>,
    pub diff: String,
    selected: Option<String>,
    older: Option<String>,
    turn: Option<String>,
    pending: Option<(u64, Action, Instant)>,
    next_id: u64,
    pub connected: bool,
    pub completed_turn: bool,
    pub accepted_prompt: Option<String>,
}

struct SavedSearch {
    id: String,
    cursors: Vec<String>,
}

enum Action {
    Init(Option<String>),
    List {
        saved: Option<SavedSearch>,
        term: String,
        cursor: Option<String>,
    },
    Read(String),
    Fork(String),
    Turns(String, Option<String>),
    Start(String, Option<String>),
    Resume(String, String),
    Send(String),
    Interrupt,
    Limits,
}

fn sessions(root: &Path, value: &Value) -> Vec<Session> {
    value["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            if Path::new(v["cwd"].as_str()?) != root {
                return None;
            }
            let title = v["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(v["preview"].as_str())
                .unwrap_or_default();
            Some(Session {
                id: v["id"].as_str()?.to_owned(),
                title: title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(96)
                    .collect(),
            })
        })
        .collect()
}

#[derive(Default)]
struct AccountLimits {
    bucket: Option<String>,
    windows: [Option<LimitWindow>; 2],
}

#[derive(Clone, Copy, Debug)]
struct LimitWindow {
    used: u64,
    minutes: Option<u64>,
    reset: Option<u64>,
}

impl AccountLimits {
    fn update(&mut self, data: &Value, full: bool) {
        let codex = &data["rateLimitsByLimitId"]["codex"];
        let (item, id) = if full && codex.is_object() {
            (codex, Some("codex"))
        } else {
            let item = &data["rateLimits"];
            (item, item["limitId"].as_str())
        };
        if full {
            *self = Self {
                bucket: id.map(str::to_owned),
                ..Self::default()
            };
        } else if id.is_some() && id != self.bucket.as_deref() {
            return;
        }
        for (name, slot) in ["primary", "secondary"].into_iter().zip(&mut self.windows) {
            let row = &item[name];
            if row.is_null() {
                continue;
            }
            let prior = slot.as_ref();
            let minutes = row["windowDurationMins"]
                .as_u64()
                .filter(|&m| m > 0)
                .or_else(|| prior.and_then(|w| w.minutes));
            *slot = row["usedPercent"]
                .as_u64()
                .filter(|&u| u <= 100)
                .map(|used| LimitWindow {
                    used,
                    minutes,
                    reset: row["resetsAt"]
                        .as_u64()
                        .filter(|&v| v > 0 && v < 253402300800)
                        .or_else(|| prior.filter(|w| w.minutes == minutes).and_then(|w| w.reset)),
                });
        }
    }

    #[cfg(test)]
    fn display(&self, now: u64) -> String {
        QuotaSnapshot {
            windows: Some(self.windows),
            now,
            checking: false,
        }
        .format_with(|key| key)
    }
}

/// Localized views can preserve the quota and reset time captured at refresh.
#[derive(Debug)]
pub struct QuotaSnapshot {
    windows: Option<[Option<LimitWindow>; 2]>,
    now: u64,
    checking: bool,
}
impl QuotaSnapshot {
    pub fn reached(&self) -> bool {
        self.windows.as_ref().is_some_and(|windows| {
            windows
                .iter()
                .flatten()
                .any(|w| w.used == 100 && w.reset.is_none_or(|t| t > self.now))
        })
    }
    pub fn format_with(&self, tr: fn(&'static str) -> &'static str) -> String {
        if self.checking {
            return tr("Checking account limits…").into();
        }
        let Some(windows) = &self.windows else {
            return tr("Usage not requested").into();
        };
        let now = self.now;

        let mut rows = Vec::new();
        for (name, slot) in ["primary", "secondary"].into_iter().zip(windows) {
            let Some(w) = slot else { continue };
            let label = match w.minutes {
                Some(m) if m % 1440 == 0 => format!("{}d", m / 1440),
                Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                Some(m) => format!("{m}m"),
                None => tr(name).into(),
            };
            let reset = match w.reset {
                Some(t) if t <= now => {
                    rows.push(format!("{label} · {}", tr("refresh usage")));
                    continue;
                }
                Some(t) => {
                    let m = (t - now).div_ceil(60);
                    format!(" · {} {}h {}m", tr("resets in"), m / 60, m % 60)
                }
                None => String::new(),
            };
            rows.push(format!(
                "{label} · {}% {} · {}% {}{reset}",
                w.used,
                tr("used"),
                100 - w.used,
                tr("left")
            ));
        }
        if rows.is_empty() {
            tr("Usage unavailable").into()
        } else {
            rows.join("    ")
        }
    }
}

fn history_turns<'a>(turns: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let mut lines = Vec::new();
    for item in turns.flat_map(|t| t["items"].as_array().into_iter().flatten()) {
        match item["type"].as_str() {
            Some("userMessage") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(text) = part["text"].as_str() {
                        lines.push(format!("You   {text}"))
                    }
                }
            }
            Some("agentMessage") => {
                if let Some(text) = item["text"].as_str() {
                    lines.push(format!("Codex   {text}"))
                }
            }
            _ => {}
        }
    }
    lines
}

impl Client {
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::open_as(root, crate::policy::Actor::User)
    }
    pub(crate) fn open_as(root: &Path, actor: crate::policy::Actor) -> io::Result<Self> {
        let root = root.canonicalize()?;
        crate::policy::check_for(&root, actor, crate::policy::Action::Agent)?;
        let transport = Transport::open(&root)?;
        let key = crate::usage::project_id(&root);
        let mut client = Self::connect(root, transport)?;
        client.actor = actor;
        client.project = Some(key);
        Ok(client)
    }
    pub(crate) fn open_edit_task(
        project: &Path,
        target: &crate::worktrees::EditTarget,
    ) -> io::Result<Self> {
        if project != target.project() {
            return Err(io::Error::other("Role project changed"));
        }
        let lease = target.acquire()?;
        // This is an explicit one-task user delegation, not a writable role profile.
        let mut client = Self::open(target.path())?;
        client.project = Some(crate::usage::project_id(project));
        client.edit_lease = Some(lease);
        Ok(client)
    }
    fn connect(root: PathBuf, transport: Transport) -> io::Result<Self> {
        let mut c = Self {
            project: None,
            run: None,
            actor: crate::policy::Actor::User,
            last_tokens: None,
            usage_start: None,
            editing: false,
            approval: None,
            approvals: Default::default(),
            patches: Default::default(),
            transport,
            edit_lease: None,
            root,
            sessions: vec![],
            session_page: None,
            messages: vec![],
            status: "Connecting…".into(),
            limits: None,
            tokens: None,
            diff: String::new(),
            selected: None,
            older: None,
            turn: None,
            pending: None,
            next_id: 0,
            connected: false,
            completed_turn: false,
            accepted_prompt: None,
        };
        c.request(Action::Init(None),"initialize",json!({"clientInfo":{"name":"kitweft","title":"Kitweft","version":env!("CARGO_PKG_VERSION")}}))?;
        Ok(c)
    }
    fn request(&mut self, action: Action, method: &str, params: Value) -> io::Result<()> {
        if let Some(lease) = &self.edit_lease
            && !matches!(action, Action::Interrupt)
        {
            lease
                .target
                .check(matches!(action, Action::Start(..) | Action::Send(_)))?;
        }
        if self.project.is_some() && !matches!(action, Action::Interrupt) {
            crate::policy::check_for(&self.root, self.actor, crate::policy::Action::Agent)?;
            if matches!(
                action,
                Action::Start(..) | Action::Resume(..) | Action::Send(_) | Action::Fork(_)
            ) {
                crate::policy::check_for(&self.root, self.actor, crate::policy::Action::Transfer)?;
            }
            if self.editing
                && matches!(
                    action,
                    Action::Start(..) | Action::Resume(..) | Action::Send(_)
                )
            {
                crate::policy::check_for(
                    &self.root,
                    self.actor,
                    crate::policy::Action::AgentWrite,
                )?;
            }
        }
        if self.pending.is_some() {
            return Err(io::Error::other("Another request is pending"));
        }
        if matches!(action, Action::Send(_))
            && let Some(lease) = self.edit_lease.as_mut()
        {
            lease.mark_sent()?;
        }
        self.next_id += 1;
        self.transport
            .send(json!({"id":self.next_id,"method":method,"params":params}))?;
        self.pending = Some((self.next_id, action, Instant::now()));
        Ok(())
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.turn.is_some()
    }
    pub fn running(&self) -> bool {
        self.turn.is_some()
    }
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn selected_answer(
        &self,
        index: usize,
        expected: &str,
        thread: Option<&str>,
    ) -> Option<&str> {
        let message = self.messages.get(index)?;
        if self.selected() != thread || message != expected {
            return None;
        }
        message.strip_prefix("Codex   ")
    }

    pub fn answer_for_clipboard(
        &self,
        index: usize,
        expected: &str,
        thread: Option<&str>,
    ) -> io::Result<&str> {
        let answer = self
            .selected_answer(index, expected, thread)
            .ok_or_else(|| io::Error::other("The selected answer changed. Select it again."))?;
        crate::memory::copyable_answer(&self.root, answer)?;
        Ok(answer)
    }

    fn ready(&self) -> io::Result<()> {
        if self.connected && !self.busy() {
            Ok(())
        } else {
            Err(io::Error::other("Wait for the current request"))
        }
    }
    pub fn refresh(&mut self) -> io::Result<()> {
        self.search_sessions("")
    }
    pub fn reopen_saved(&mut self, id: String) -> io::Result<()> {
        if !crate::session::valid_session_id(&id) {
            return Err(io::Error::other("Invalid saved session"));
        }
        if let Some((_, Action::Init(saved @ None), _)) = self.pending.as_mut() {
            *saved = Some(id);
            return Ok(());
        }
        self.list_sessions("", Some(id))
    }
    pub fn search_sessions(&mut self, term: &str) -> io::Result<()> {
        self.list_sessions(term, None)
    }
    fn list_sessions(&mut self, term: &str, saved: Option<String>) -> io::Result<()> {
        self.request_sessions(
            term,
            saved.map(|id| SavedSearch {
                id,
                cursors: Vec::new(),
            }),
            None,
        )
    }
    pub fn has_more_sessions(&self, term: &str) -> bool {
        self.session_page
            .as_ref()
            .is_some_and(|(query, _)| query == term.trim())
    }
    pub fn more_sessions(&mut self, term: &str) -> io::Result<()> {
        if !self.has_more_sessions(term) {
            return Err(io::Error::other(
                "Search again before loading more sessions",
            ));
        }
        let cursor = self.session_page.as_ref().map(|(_, cursor)| cursor.clone());
        self.request_sessions(term, None, cursor)
    }
    fn request_sessions(
        &mut self,
        term: &str,
        saved: Option<SavedSearch>,
        cursor: Option<String>,
    ) -> io::Result<()> {
        self.ready()?;
        let term = term.trim();
        if term.len() > 256 || term.chars().any(char::is_control) {
            return Err(io::Error::other("Search by up to 256 bytes of title text"));
        }
        let mut params = json!({"cwd":self.root,"limit":50,"archived":false});
        if !term.is_empty() {
            params["searchTerm"] = json!(term);
        }
        self.status = "Reading project sessions…".into();
        if let Some(page) = &cursor {
            params["cursor"] = json!(page);
        }
        self.request(
            Action::List {
                saved,
                term: term.to_owned(),
                cursor,
            },
            "thread/list",
            params,
        )
    }
    pub fn fork_selected(&mut self, expected: &str) -> io::Result<()> {
        self.ready()?;
        if self.selected() != Some(expected) || expected.is_empty() {
            return Err(io::Error::other("Selected session changed. Review again."));
        }
        self.status = "Creating a separate conversation…".into();
        self.request(
            Action::Fork(expected.to_owned()),
            "thread/fork",
            json!({
                "threadId":expected,"cwd":self.root,"excludeTurns":true,
                "approvalPolicy":"never","sandbox":"read-only"
            }),
        )
    }
    pub fn quota_snapshot(&self) -> QuotaSnapshot {
        QuotaSnapshot {
            checking: matches!(self.pending, Some((_, Action::Limits, _))),
            windows: self.limits.as_ref().map(|limits| limits.windows),
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        }
    }
    pub fn limits(&self) -> String {
        self.quota_snapshot().format_with(|key| key)
    }
    pub fn quota_reached(&self) -> bool {
        self.quota_snapshot().reached()
    }
    pub fn usage(&mut self) -> io::Result<()> {
        self.ready()?;

        self.request(
            Action::Limits,
            "account/rateLimits/read",
            json!({"excludeResetCreditDetails":true}),
        )
    }
    pub fn read(&mut self, id: String) -> io::Result<()> {
        self.ready()?;
        if !self.sessions.iter().any(|s| s.id == id) {
            return Err(io::Error::other("Unknown project session"));
        }
        self.status = "Reading conversation…".into();
        self.request(
            Action::Read(id.clone()),
            "thread/read",
            json!({"threadId":id,"includeTurns":false}),
        )
    }
    fn page(&mut self, id: String, cursor: Option<String>) -> io::Result<()> {
        self.request(Action::Turns(id.clone(),cursor.clone()),"thread/turns/list",
            json!({"threadId":id,"cursor":cursor,"sortDirection":"desc","itemsView":"summary","limit":12}))
    }
    pub fn has_older(&self) -> bool {
        self.older.is_some()
    }
    pub fn read_older(&mut self) -> io::Result<()> {
        self.ready()?;
        let id = self
            .selected
            .clone()
            .ok_or_else(|| io::Error::other("Select a project session first"))?;
        let cursor = self
            .older
            .clone()
            .ok_or_else(|| io::Error::other("No older messages"))?;
        self.page(id, Some(cursor))
    }
    pub fn new_chat(&mut self) -> io::Result<()> {
        self.ready()?;
        self.selected = None;
        self.older = None;
        self.messages.clear();
        self.tokens = None;
        self.diff.clear();
        self.status = "New session · Created on send".into();
        Ok(())
    }
    pub fn submit(&mut self, text: String) -> io::Result<()> {
        self.begin(text, false, None)
    }
    pub fn work(&mut self, text: String) -> io::Result<()> {
        self.begin(text, true, None)
    }
    pub(crate) fn submit_role(&mut self, text: String, model: &str) -> io::Result<()> {
        if self.selected.is_some() {
            return Err(io::Error::other("Role model requires a fresh thread"));
        }
        self.begin(
            text,
            self.edit_lease.is_some(),
            (!model.is_empty()).then(|| model.to_owned()),
        )
    }
    fn begin(&mut self, text: String, editing: bool, model: Option<String>) -> io::Result<()> {
        self.ready()?;
        if self.quota_reached() {
            return Err(io::Error::other(
                "Codex limit reached. Refresh Usage or choose another provider.",
            ));
        }
        if text.trim().is_empty() {
            return Err(io::Error::other("Enter a prompt"));
        }
        let mut params = json!({"cwd":self.root,"sandbox":"read-only","approvalPolicy":"never","approvalsReviewer":"user"});
        if self.project.is_some() {
            crate::usage::Ledger::local()?.check_limit()?;
        }
        self.editing = editing;
        if editing {
            params["config"] = json!({"sandbox_workspace_write.network_access":false,"sandbox_workspace_write.exclude_tmpdir_env_var":true,"sandbox_workspace_write.exclude_slash_tmp":true});
            params["sandbox"] = json!("workspace-write");
            params["approvalPolicy"] = json!("untrusted");
        }
        self.status = "Preparing session…".into();
        if let Some(id) = self.selected.clone() {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            self.request(Action::Resume(id, text), "thread/resume", params)
        } else {
            if let Some(id) = &model {
                params["model"] = json!(id);
            }
            self.request(Action::Start(text, model), "thread/start", params)
        }
    }
    fn queue_decision(
        &mut self,
        kind: RequestKind,
        action: Decision,
        message: Value,
        run: Option<i64>,
    ) -> io::Result<()> {
        let result = self.transport.send(message);
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
        {
            self.approval = None;
            self.approvals.clear();
            self.connected = false;
            self.status = "Connection lost · pending approvals expired".into();
        }
        if let Some(project) = self.project
            && crate::usage::Ledger::local()
                .and_then(|db| db.decision(project, kind, action, result.is_ok(), run))
                .is_err()
        {
            self.messages
                .push("Could not record the approval decision locally".into());
        }
        result
    }

    pub fn decide(&mut self, expected: &Approval, allow: bool) -> io::Result<()> {
        self.resolve(
            expected,
            if allow {
                Decision::AcceptedOnce
            } else {
                Decision::Declined
            },
        )
    }

    fn resolve(&mut self, expected: &Approval, decision: Decision) -> io::Result<()> {
        if self.approval.as_ref() != Some(expected) || self.turn.is_none() {
            return Err(io::Error::other("This approval request expired"));
        }
        let allow = decision == Decision::AcceptedOnce;
        if allow && let Some(lease) = &self.edit_lease {
            lease.target.check(false)?;
        }
        if allow && self.project.is_some() {
            crate::policy::check_for(&self.root, self.actor, crate::policy::Action::Agent)?;
            crate::policy::check_for(&self.root, self.actor, crate::policy::Action::AgentWrite)?;
        }
        self.queue_decision(
            expected.kind,
            decision,
            json!({"id":expected.id,"result":{"decision":if allow{"accept"}else{"decline"}}}),
            self.run,
        )?;
        self.approval = self.approvals.pop_front();
        self.status = if allow { "Allowed once" } else { "Declined" }.into();
        Ok(())
    }

    fn approval_request(&mut self, request: &Value) -> io::Result<()> {
        let p = &request["params"];
        let id = &request["id"];
        let kind = match request["method"].as_str() {
            Some("item/commandExecution/requestApproval") => RequestKind::Command,
            Some("item/fileChange/requestApproval") => RequestKind::FileChange,
            _ => RequestKind::Other,
        };
        let details = match request["method"].as_str() {
            Some("item/commandExecution/requestApproval")
                if p["networkApprovalContext"].is_null()
                    && (p["kind"].is_null() || p["kind"] == "command") =>
            {
                p["command"]
                    .as_str()
                    .filter(|c| !c.is_empty() && c.len() <= 4096)
                    .zip(
                        p["cwd"]
                            .as_str()
                            .and_then(|cwd| Path::new(cwd).canonicalize().ok()),
                    )
                    .filter(|(_, dir)| dir.starts_with(&self.root))
                    .map(|(c, d)| (c.to_string(), d))
            }
            Some("item/fileChange/requestApproval") if p["grantRoot"].is_null() => p["itemId"]
                .as_str()
                .and_then(|key| self.patches.get(key))
                .map(|diff| (diff.clone(), self.root.clone())),
            _ => None,
        };
        if self.editing
            && self.turn.is_some()
            && self.approvals.len() < 16
            && p["threadId"].as_str() == self.selected()
            && p["turnId"].as_str() == self.turn.as_deref()
            && let Some((command, directory)) = details
        {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            if self
                .approval
                .iter()
                .chain(self.approvals.iter())
                .any(|queued| queued.id == *id)
            {
                return Ok(());
            }
            let approval = Approval {
                instance: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                kind,
                id: id.clone(),
                command,
                directory,
                reason: p["reason"].as_str().unwrap_or_default().to_owned(),
            };
            if self.approval.is_none() {
                self.approval = Some(approval)
            } else {
                self.approvals.push_back(approval)
            }
            self.status = "Approval required".into();
            return Ok(());
        }
        let run = if self.turn.is_some()
            && p["turnId"].as_str() == self.turn.as_deref()
            && p["threadId"].as_str() == self.selected()
        {
            self.run
        } else {
            None
        };
        self.queue_decision(kind, Decision::PolicyDenied, deny(id, request), run)?;
        self.status = "Unsupported tool request denied".into();
        Ok(())
    }

    pub fn interrupt(&mut self) -> io::Result<()> {
        while let Some(approval) = self.approval.clone() {
            self.resolve(&approval, Decision::Interrupted)?;
        }
        let Some(turn) = &self.turn else {
            return Err(io::Error::other("No active turn"));
        };
        self.request(
            Action::Interrupt,
            "turn/interrupt",
            json!({"threadId":self.selected,"turnId":turn}),
        )
    }
    pub fn poll(&mut self) -> io::Result<bool> {
        let mut changed = false;
        for _ in 0..128 {
            let value = match self.transport.receive() {
                Ok(Some(v)) => v,
                Ok(None) => break,
                Err(e)
                    if e.kind() == io::ErrorKind::InvalidData
                        && matches!(
                            self.pending,
                            Some((_, Action::Read(_) | Action::Turns(..), _))
                        ) =>
                {
                    // A malformed notification has no reliable request ID.
                    self.status =
                        "Invalid or oversized frame · waiting for the matching history response"
                            .into();
                    changed = true;
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData && self.running() => {
                    self.status = "A Codex event could not be decoded. Check the session.".into();
                    changed = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            changed = true;
            if value.get("method").is_some() {
                if value.get("id").is_some() {
                    self.approval_request(&value)?;
                } else {
                    self.event(&value)
                }
            } else if let Some(id) = value["id"].as_u64()
                && self.pending.as_ref().is_some_and(|p| p.0 == id)
            {
                let (_, action, _) = self.pending.take().unwrap();
                if value.get("error").is_some() {
                    if matches!(action, Action::Turns(..)) {
                        self.status =
                            "History unavailable · reopen the session to retry loading".into();
                        continue;
                    }
                    if matches!(action, Action::Limits) && !self.quota_reached() {
                        self.limits = Some(AccountLimits::default());
                    }
                    self.status = format!(
                        "Codex error · {}",
                        value["error"]["message"]
                            .as_str()
                            .unwrap_or("Request failed")
                            .chars()
                            .take(200)
                            .collect::<String>()
                    );
                } else {
                    self.result(action, &value["result"])?;
                }
            }
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.2.elapsed() > Duration::from_secs(45))
        {
            if matches!(
                self.pending,
                Some((_, Action::Read(_) | Action::Turns(..), _))
            ) {
                self.pending = None;
                self.status = "History timed out · reopen the session to retry loading".into();
                return Ok(true);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "No response from Codex. Check the session before retrying.",
            ));
        }
        Ok(changed)
    }
    fn result(&mut self, action: Action, value: &Value) -> io::Result<()> {
        match action {
            Action::Init(saved) => {
                self.transport.send(json!({"method":"initialized"}))?;
                self.connected = true;
                self.list_sessions("", saved)?;
            }
            Action::List {
                saved,
                term,
                cursor,
            } => {
                if !value["data"]
                    .as_array()
                    .is_some_and(|rows| rows.len() <= 50)
                {
                    self.status = "Invalid session page. Retry the search.".into();
                    return Ok(());
                }
                if cursor.is_none() {
                    self.sessions.clear();
                }
                let mut seen = self
                    .sessions
                    .iter()
                    .map(|s| s.id.clone())
                    .collect::<std::collections::HashSet<_>>();
                self.sessions.extend(
                    sessions(&self.root, value)
                        .into_iter()
                        .filter(|s| !s.id.is_empty() && seen.insert(s.id.clone())),
                );
                self.session_page = value["nextCursor"]
                    .as_str()
                    .filter(|v| {
                        !v.is_empty()
                            && v.len() <= 4096
                            && !v.chars().any(char::is_control)
                            && Some(*v) != cursor.as_deref()
                    })
                    .map(|next| (term, next.to_owned()));
                self.status = format!("Connected · {} recent sessions", self.sessions.len());
                if let Some(mut search) = saved {
                    if self.sessions.iter().any(|session| session.id == search.id) {
                        self.read(search.id)?;
                    } else if let Some((_, next)) = &self.session_page
                        && search.cursors.len() < 4
                        && !search.cursors.contains(next)
                    {
                        // Only explicit restore follows cursors. Bound it to five pages including the first.
                        let next = next.clone();
                        search.cursors.push(next.clone());
                        self.request_sessions("", Some(search), Some(next))?;
                    } else {
                        self.status = "Saved conversation missing from recent project sessions. Search by title.".into();
                    }
                }
            }
            Action::Turns(id, cursor) => {
                let Some(data) = value["data"].as_array() else {
                    self.status = "Could not read this history page".into();
                    return Ok(());
                };
                if cursor.is_some()
                    && (self.selected() != Some(id.as_str()) || self.older != cursor)
                {
                    self.status = "History changed. Reopen the session.".into();
                    return Ok(());
                }
                let mut messages = history_turns(data.iter().rev());
                let existing = if cursor.is_some() {
                    self.messages.as_slice()
                } else {
                    &[]
                };
                let bytes: usize = messages.iter().chain(existing).map(String::len).sum();
                if bytes > 4 * 1024 * 1024 || messages.len() + existing.len() > 2000 {
                    if cursor.is_some() {
                        self.older = None;
                    }
                    self.status = "History display limit reached · no more messages loaded.".into();
                    return Ok(());
                }
                if cursor.is_some() {
                    messages.append(&mut self.messages);
                } else {
                    self.selected = Some(id);
                    self.diff.clear();
                    self.tokens = None;
                }
                self.messages = messages;
                self.older = value["nextCursor"]
                    .as_str()
                    .filter(|s| !s.is_empty() && Some(*s) != cursor.as_deref())
                    .map(str::to_owned);
                self.status = "Session loaded".into();
            }
            Action::Limits => self.limits.get_or_insert_default().update(value, true),
            Action::Interrupt => {
                if self.running() {
                    self.status = "Interrupt requested".into()
                }
            }
            Action::Send(prompt) => {
                if self.turn.is_none() {
                    self.turn = Some(
                        value["turn"]["id"]
                            .as_str()
                            .ok_or_else(|| io::Error::other("Missing turn ID"))?
                            .to_string(),
                    );
                    self.accept(prompt);
                }
            }
            action => {
                let thread = &value["thread"];
                let id = thread["id"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("Missing thread ID"))?;
                if thread["cwd"].as_str().map(Path::new) != Some(&self.root)
                    || matches!(&action,Action::Read(expected)|Action::Resume(expected,_) if expected!=id)
                {
                    return Err(io::Error::other("Unexpected project or session"));
                }
                if let Action::Fork(source) = &action {
                    if source == id
                        || id.is_empty()
                        || self.selected() != Some(source.as_str())
                        || value["sandbox"]["type"] != "readOnly"
                        || value["approvalPolicy"] != "never"
                    {
                        self.status = "Unconfirmed fork. Refresh sessions before retrying.".into();
                        return Ok(());
                    }
                    self.sessions.insert(
                        0,
                        Session {
                            id: id.to_owned(),
                            title: "Forked conversation".into(),
                        },
                    );
                    self.selected = Some(id.to_owned());
                    self.diff.clear();
                    self.messages.clear();
                    self.older = None;
                    self.tokens = None;
                    self.status = "Fork created · reading history".into();
                    return self.page(id.to_owned(), None);
                }
                if matches!(action, Action::Read(_)) {
                    return self.page(id.to_owned(), None);
                }
                if matches!(action, Action::Start(..) | Action::Resume(..)) {
                    let policy = &value["sandbox"];
                    let valid = if self.editing {
                        policy["type"] == "workspaceWrite"
                            && value["approvalPolicy"] == "untrusted"
                            && value["approvalsReviewer"] == "user"
                            && (self.edit_lease.is_none()
                                || (policy["networkAccess"] == false
                                    && policy["excludeTmpdirEnvVar"] == true
                                    && policy["excludeSlashTmp"] == true
                                    && policy["writableRoots"].as_array().is_some_and(|roots| {
                                        roots.iter().all(|root| {
                                            root.as_str().is_some_and(|p| Path::new(p) == self.root)
                                        })
                                    })))
                            && policy["networkAccess"] != true
                            && policy["writableRoots"].as_array().is_none_or(|paths| {
                                paths.iter().all(|p| {
                                    p.as_str()
                                        .and_then(|p| Path::new(p).canonicalize().ok())
                                        .is_some_and(|p| p.starts_with(&self.root))
                                })
                            })
                    } else {
                        policy["type"] == "readOnly" && value["approvalPolicy"] == "never"
                    };
                    if !valid {
                        self.status =
                            "Requested sandbox policy was not confirmed. No turn sent.".into();
                        return Ok(());
                    }
                    if thread["status"]["type"] == "active" {
                        self.status = "This session is already running".into();
                        return Ok(());
                    }
                }
                let requested_model = match &action {
                    Action::Start(_, Some(model)) => {
                        if value["model"].as_str() != Some(model.as_str()) {
                            self.status = "Requested model was not confirmed. No turn sent.".into();
                            return Ok(());
                        }
                        Some(model.clone())
                    }
                    _ => None,
                };
                self.usage_start = if matches!(action, Action::Start(..)) {
                    Some(0)
                } else if self.selected() == Some(id) {
                    self.tokens
                } else {
                    None
                };
                self.selected = Some(id.to_owned());
                if matches!(action, Action::Start(..)) {
                    self.messages.clear();
                    self.older = None;
                }
                self.tokens = None;
                self.diff.clear();
                self.status = "Session loaded".into();
                if let Action::Start(prompt, _) | Action::Resume(_, prompt) = action {
                    if self.quota_reached() {
                        self.status = "Codex limit reached. No turn sent. Refresh Usage.".into();
                        return Ok(());
                    }
                    // Another workspace may have spent the remaining budget during start/resume.
                    if self.project.is_some()
                        && let Err(error) =
                            crate::usage::Ledger::local().and_then(|db| db.check_limit())
                    {
                        self.status = format!("No turn sent · {error}");
                        return Ok(());
                    }
                    let mut params = json!({"threadId":id,"input":[{"type":"text","text":prompt,"text_elements":[]} ]});
                    if let Some(model) = requested_model {
                        params["model"] = json!(model);
                    }
                    self.request(Action::Send(prompt), "turn/start", params)?;
                    self.status = "Sending…".into();
                }
            }
        }
        Ok(())
    }
    fn accept(&mut self, prompt: String) {
        if let Some(id) = &self.selected
            && !self.sessions.iter().any(|s| s.id == *id)
        {
            self.sessions.insert(
                0,
                Session {
                    id: id.clone(),
                    title: prompt.chars().take(80).collect(),
                },
            );
        }
        self.run = self.project.and_then(|project| {
            match crate::usage::Ledger::local().and_then(|db| db.start_codex(project)) {
                Ok(id) => {
                    self.messages.push(format!("run:{id} · Codex"));
                    Some(id)
                }
                Err(_) => {
                    self.messages.push("Run history unavailable".into());
                    None
                }
            }
        });
        self.messages.push(format!("You   {prompt}"));
        self.last_tokens = None;
        self.accepted_prompt = Some(prompt);
        self.status = "Working…".into();
    }
    fn event(&mut self, value: &Value) {
        let p = &value["params"];
        if value["method"] == "account/updated" {
            self.limits = None;
            if matches!(self.pending, Some((_, Action::Limits, _))) {
                self.pending = None;
            }
            return;
        }
        if value["method"] == "account/rateLimits/updated" {
            if let Some(limits) = &mut self.limits {
                limits.update(p, false);
            }
            return;
        }
        if self.selected.is_none() || p["threadId"].as_str() != self.selected() {
            return;
        }
        if value["method"] == "turn/started"
            && let Some(id) = p["turn"]["id"].as_str()
            && matches!(self.pending, Some((_, Action::Send(_), _)))
            && let Some((_, Action::Send(prompt), _)) = self.pending.take()
        {
            self.turn = Some(id.to_owned());
            self.accept(prompt);
        }
        if self.turn.is_none()
            || p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str()) != self.turn.as_deref()
        {
            return;
        }
        match value["method"].as_str() {
            Some("item/started") if p["item"]["type"] == "fileChange" => {
                if let Some(key) = p["item"]["id"].as_str()
                    && self.patches.len() < 32
                    && let Some(summary) = patch_summary(&self.root, &p["item"]["changes"])
                {
                    self.patches.insert(key.to_owned(), summary);
                }
            }
            Some("item/completed") if p["item"]["type"] == "fileChange" => {
                if let Some(key) = p["item"]["id"].as_str() {
                    self.patches.remove(key);
                }
            }
            Some("item/completed") if p["item"]["type"] == "agentMessage" => {
                if let Some(text) = p["item"]["text"].as_str() {
                    self.messages.push(format!("Codex   {text}"))
                }
            }
            Some("item/completed") if p["item"]["type"] == "commandExecution" => {
                let item = &p["item"];
                self.messages.push(format!(
                    "Command · {} · exit {}\n{}",
                    item["command"].as_str().unwrap_or_default(),
                    item["exitCode"],
                    item["aggregatedOutput"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(12000)
                        .collect::<String>()
                ));
            }
            Some("thread/tokenUsage/updated") => {
                let total = p["tokenUsage"]["total"]["totalTokens"].as_u64();
                let last = p["tokenUsage"]["last"]["totalTokens"].as_u64();
                if self.usage_start.is_none() {
                    self.usage_start = total.zip(last).and_then(|(t, l)| t.checked_sub(l))
                }
                self.last_tokens = total
                    .zip(self.usage_start)
                    .and_then(|(n, start)| n.checked_sub(start));
                self.tokens = total;
            }
            Some("turn/diff/updated") => {
                self.diff = p["diff"].as_str().unwrap_or_default().to_owned()
            }
            Some("turn/completed") => {
                if matches!(
                    p["turn"]["status"].as_str(),
                    Some("completed" | "failed" | "interrupted")
                ) && let Some(lease) = self.edit_lease.as_mut()
                    && let Err(error) = lease.finish()
                {
                    self.messages
                        .push(format!("Inspect edit before reuse · {error}"));
                }
                self.completed_turn |= p["turn"]["status"] == "completed";
                self.status = format!(
                    "Turn · {}",
                    p["turn"]["status"].as_str().unwrap_or("unknown")
                );
                if let Some(project) = self.project
                    && crate::usage::Ledger::local()
                        .and_then(|db| {
                            if let Some(run) = self.run {
                                db.finish_codex(
                                    project,
                                    run,
                                    p["turn"]["status"].as_str().unwrap_or_default(),
                                    !self.diff.is_empty(),
                                    self.last_tokens,
                                )
                            } else {
                                db.record(
                                    project,
                                    crate::usage::Source::Codex,
                                    self.last_tokens,
                                    None,
                                )
                            }
                        })
                        .is_err()
                {
                    self.messages.push("Usage could not be recorded".into());
                }
                self.approval = None;
                self.approvals.clear();
                self.patches.clear();
                self.editing = false;
                self.turn = None;
                if matches!(
                    self.pending,
                    Some((_, Action::Send(_) | Action::Interrupt, _))
                ) {
                    self.pending = None
                }
            }
            _ => {}
        }
    }
}

fn patch_summary(root: &Path, changes: &Value) -> Option<String> {
    let mut summary = String::new();
    for entry in changes.as_array()? {
        let path = root.join(entry["path"].as_str()?);
        if !entry["kind"]["move_path"].is_null() || !entry["kind"]["movePath"].is_null() {
            return None;
        }
        let relative = path.strip_prefix(root).ok()?;
        if relative.as_os_str().is_empty()
            || relative.components().any(|part| {
                !matches!(part, std::path::Component::Normal(_)) || part.as_os_str() == ".git"
            })
        {
            return None;
        }
        let parent = path.parent()?.canonicalize().ok()?;
        if !parent.starts_with(root) || path.is_symlink() {
            return None;
        }
        let kind = entry["kind"]["type"].as_str()?;
        let diff = entry["diff"].as_str()?;
        if !matches!(kind, "add" | "update" | "delete") || diff.is_empty() {
            return None;
        }
        summary.push_str(&format!("{kind} {}\n{diff}\n", relative.display()));
        if summary.len() > 65536 {
            return None;
        }
    }
    (!summary.is_empty()).then_some(summary)
}

fn deny(id: &Value, request: &Value) -> Value {
    if matches!(
        request["method"].as_str(),
        Some("item/commandExecution/requestApproval" | "item/fileChange/requestApproval")
    ) {
        json!({"id":id,"result":{"decision":"decline"}})
    } else {
        json!({"id":id,"error":{"code":-32601,"message":"Unsupported request"}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delegated_edits_pin_worktree_scope_sandbox_and_approval() {
        use crate::mission::{Engine, Mission};
        use crate::policy::{Actor, Rules};
        use crate::worktrees;
        use std::{fs, process::Command};
        const CHILD: &str = "KITWEFT_DELEGATION_FIXTURE_HOME";
        if std::env::var_os(CHILD).is_none() {
            let home =
                std::env::temp_dir().join(format!("kw-delegation-home-{}", std::process::id()));
            fs::create_dir(&home).unwrap();
            let result = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "codex::tests::delegated_edits_pin_worktree_scope_sandbox_and_approval",
                ])
                .env(CHILD, &home)
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            fs::remove_dir_all(home).unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{result:?}"
            );
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        assert_eq!(home.parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(Some(home.into_os_string()), std::env::var_os("HOME"));
        let scope = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-delegate-{}", std::process::id()));
        fs::create_dir(&scope).unwrap();
        let main = scope.join("main");
        fs::create_dir(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let result = Command::new("git")
                .current_dir(dir)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@local.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=disabled-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        git(&main, &["init", "-q", "--template="]);
        git(&main, &["commit", "--allow-empty", "-qm", "initial"]);
        let path = worktrees::create(&main, "edit-role").unwrap();
        let mut mission = Mission::new(&main, "Inspect").unwrap();
        for name in ["first", "second"] {
            mission.add(name, "Review", Engine::Codex, vec![]).unwrap();
        }
        let old = mission.preview(0).unwrap();
        mission.assign_worktree(0, Some(&path)).unwrap();
        assert!(mission.assign_worktree(1, Some(&path)).is_err());
        assert!(mission.launch(0, Engine::Codex, &old).is_err());
        let prompt = mission.preview(0).unwrap();
        assert!(prompt.contains("edit-role") && !prompt.contains("advisory mode"));
        for case in [
            "missing", "outside", "metadata", "network", "dirty", "success",
        ] {
            let (io, requests, replies) = Transport::test_pair();
            let mut c = Client::connect(path.clone(), io).unwrap();
            c.edit_lease = Some(mission.tasks[0].edit_target().unwrap().acquire().unwrap());
            let receive =
                || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(receive()["method"], "initialize");
            replies.send(Ok(json!({"id":1,"result":{}}))).unwrap();
            replies
                .send(Ok(json!({"id":2,"result":{"data":[]}})))
                .unwrap();
            c.poll().unwrap();
            receive();
            receive();
            c.submit_role(prompt.clone(), "").unwrap();
            let start = receive();
            assert_eq!(start["params"]["sandbox"], "workspace-write");
            assert_eq!(start["params"]["cwd"], json!(path));
            assert!(!start.to_string().contains("Inspect"));
            let mut sandbox = json!({"type":"workspaceWrite","networkAccess":false,"writableRoots":[],"excludeTmpdirEnvVar":true,"excludeSlashTmp":true});
            match case {
                "missing" => sandbox["excludeSlashTmp"] = Value::Null,
                "outside" => sandbox["writableRoots"] = json!([main]),
                "metadata" => sandbox["writableRoots"] = json!([main.join(".git")]),
                "network" => sandbox["networkAccess"] = json!(true),
                "dirty" => fs::write(path.join("new"), "local").unwrap(),
                _ => {}
            }
            replies.send(Ok(json!({"id":3,"result":{"thread":{"id":"t","cwd":path},"sandbox":sandbox,"approvalPolicy":"untrusted","approvalsReviewer":"user"}}))).unwrap();
            let result = c.poll();
            if case == "dirty" {
                assert!(result.is_err());
                fs::remove_file(path.join("new")).unwrap();
            } else {
                result.unwrap();
            }
            if case != "success" {
                assert!(requests.try_recv().is_err());
                continue;
            }
            assert_eq!(receive()["method"], "turn/start");
            assert!(
                worktrees::list(&main)
                    .unwrap()
                    .iter()
                    .any(|tree| tree.pending_edit.is_some())
            );
            replies
                .send(Ok(json!({"id":4,"result":{"turn":{"id":"turn"}}})))
                .unwrap();
            replies.send(Ok(json!({"id":"review","method":"item/commandExecution/requestApproval","params":{"threadId":"t","turnId":"turn","cwd":path,"command":"cargo test"}}))).unwrap();
            c.poll().unwrap();
            let approval = c.approval.clone().unwrap();
            let mut stale = approval.clone();
            stale.instance = 0;
            assert!(c.decide(&stale, true).is_err());
            let rule = crate::policy::Action::DelegatedEdit;
            let blocked = Rules::load(&main)
                .unwrap()
                .toggle_for(Actor::Role, rule)
                .unwrap();
            let denied = c.decide(&approval, true).unwrap_err();
            assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
            assert!(requests.try_recv().is_err());
            assert_eq!(c.approval.as_ref(), Some(&approval));
            blocked.toggle_for(Actor::Role, rule).unwrap();
            git(&path, &["switch", "-q", "-c", "changed"]);
            assert!(c.decide(&approval, true).is_err());
            assert!(requests.try_recv().is_err());
            c.decide(&approval, false).unwrap();
            assert_eq!(receive()["result"]["decision"], "decline");
            assert!(c.decide(&approval, true).is_err());
            git(&path, &["switch", "-q", "edit-role"]);
            c.event(&json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"other","status":"completed"}}}));
            assert!(
                worktrees::list(&main)
                    .unwrap()
                    .iter()
                    .any(|tree| tree.pending_edit.is_some())
            );
            c.event(&json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"turn","status":"interrupted"}}}));
            assert!(
                !worktrees::list(&main)
                    .unwrap()
                    .iter()
                    .any(|tree| tree.pending_edit.is_some())
            );
            git(&path, &["switch", "-q", "changed"]);
        }
        assert!(mission.preview(0).is_err());
        mission.assign_worktree(0, None).unwrap();
        assert_eq!(mission.preview(0).unwrap(), old);
        fs::remove_dir_all(scope).unwrap();
    }

    #[test]
    fn role_model_must_match_before_any_prompt_is_sent() {
        for reply in [Value::Null, json!("different"), json!("review-model")] {
            let (io, requests, replies) = Transport::test_pair();
            let mut c = Client::connect("project".into(), io).unwrap();
            let receive =
                || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
            let mut send = |v| {
                replies.send(Ok(v)).unwrap();
                c.poll().unwrap();
            };
            receive();
            send(json!({"id":1,"result":{}}));
            receive();
            receive();
            send(json!({"id":2,"result":{"data":[]}}));
            c.submit_role("local prompt".into(), "review-model")
                .unwrap();
            let start = receive();
            assert_eq!(start["params"]["model"], "review-model");
            assert_eq!(start["params"]["sandbox"], "read-only");
            assert!(!start.to_string().contains("local prompt"));
            replies.send(Ok(json!({"id":3,"result":{"thread":{"id":"t","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never","model":reply}}))).unwrap();
            c.poll().unwrap();
            if reply == "review-model" {
                let turn = receive();
                assert_eq!(turn["method"], "turn/start");
                assert_eq!(turn["params"]["model"], "review-model");
                assert_eq!(turn["params"]["input"][0]["text"], "local prompt");
            } else {
                assert!(requests.try_recv().is_err());
                assert!(c.status.contains("No turn sent"));
            }
        }
    }

    #[test]
    fn local_run_links_only_matching_approvals_and_one_completion() {
        use crate::usage::Ledger;
        use std::{env, fs, process::Command};
        if env::var_os("KITWEFT_TEST_RUN_PARENT").is_none() {
            let home = env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("kw-run-{}", std::process::id()));
            fs::create_dir(&home).unwrap();
            let result = Command::new(env::current_exe().unwrap())
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("KITWEFT_TEST_RUN_PARENT", std::process::id().to_string())
                .args([
                    "--exact",
                    "codex::tests::local_run_links_only_matching_approvals_and_one_completion",
                ])
                .output()
                .unwrap();
            fs::remove_dir_all(home).unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{result:?}"
            );
            return;
        }
        let parent = env::var("KITWEFT_TEST_RUN_PARENT")
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert_eq!(
            PathBuf::from(env::var_os("HOME").unwrap()),
            env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("kw-run-{parent}"))
        );
        let (io, _requests, _replies) = Transport::test_pair();
        let mut client = Client::connect("project".into(), io).unwrap();
        client.project = Some(42);
        client.selected = Some("t".into());
        client.turn = Some("a".into());
        client.accept("private text".into());
        for turn in ["other", "a"] {
            client.approval_request(&json!({"method":"item/commandExecution/requestApproval","id":turn,"params":{"threadId":"t","turnId":turn,"command":"private command"}})).unwrap();
        }
        client.event(&json!({"method":"turn/diff/updated","params":{"threadId":"t","turnId":"a","diff":"private change"}}));
        for _ in 0..2 {
            client.event(&json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"a","status":"failed"}}}));
        }
        let events = Ledger::local().unwrap().timeline(42, None, 10).unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(
            events
                .iter()
                .filter(|e| e.summary.starts_with("run:1 · "))
                .count(),
            2
        );
        assert!(
            events
                .iter()
                .any(|e| e.id == "decision:1" && !e.summary.contains("run:"))
        );
        assert!(
            events
                .iter()
                .any(|e| e.id == "run:1" && e.summary == "failed · diff reported")
        );
        assert!(events.iter().all(|e| !e.summary.contains("private")));

        // This child process has an isolated ledger shared by both simulated workspaces.
        let db = Ledger::local().unwrap();
        let root = PathBuf::from(env::var_os("HOME").unwrap());
        for (index, resume) in [false, true].into_iter().enumerate() {
            let (io, requests, replies) = Transport::test_pair();
            let mut client = Client::connect(root.clone(), io).unwrap();
            requests.try_recv().unwrap();
            client.pending = None;
            client.connected = true;
            client.project = Some(42);
            client.selected = resume.then(|| "t".into());
            db.set_limits((index as i64 + 1) * 100_000, 0).unwrap();
            client.submit("private prompt".into()).unwrap();
            let request: Value = serde_json::from_slice(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(
                request["method"],
                if resume {
                    "thread/resume"
                } else {
                    "thread/start"
                }
            );
            assert!(!request.to_string().contains("private prompt"));
            db.record(43, crate::usage::Source::Claude, Some(1), Some(0.1))
                .unwrap();
            replies.send(Ok(json!({"id":request["id"],"result":{"thread":{"id":"t","cwd":root},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"}}))).unwrap();
            client.poll().unwrap();
            assert!(
                client.status.contains("Recorded spending limit reached"),
                "{}",
                client.status
            );
            assert!(!client.busy() && client.connected);
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn app_server_conversation_with_out_of_order_notifications() {
        let (io, requests, replies) = Transport::test_pair();
        let mut c = Client::connect("project".into(), io).unwrap();
        let receive = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        let send = |v| replies.send(Ok(v)).unwrap();
        assert_eq!(receive()["method"], "initialize");
        send(json!({"id":1,"result":{}}));
        c.poll().unwrap();
        assert_eq!(receive()["method"], "initialized");
        assert_eq!(receive()["method"], "thread/list");
        send(json!({"id":2,"result":{"data":[]}}));
        c.poll().unwrap();
        c.submit("check".into()).unwrap();
        assert_eq!(receive()["params"]["sandbox"], "read-only");
        send(
            json!({"id":3,"result":{"thread":{"id":"t","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"}}),
        );
        c.poll().unwrap();
        assert_eq!(receive()["method"], "turn/start");
        assert!(c.submit("repeat".into()).is_err());
        send(json!({"method":"turn/started","params":{"threadId":"t","turn":{"id":"a"}}}));
        send(
            json!({"method":"item/completed","params":{"threadId":"t","turnId":"a","item":{"type":"agentMessage","text":"ok"}}}),
        );
        send(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"a","tokenUsage":{"total":{"totalTokens":19}}}}),
        );
        send(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"other","turnId":"a","tokenUsage":{"total":{"totalTokens":999}}}}),
        );
        send(
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"a","status":"completed"}}}),
        );
        send(json!({"id":4,"result":{"turn":{"id":"a"}}}));
        c.poll().unwrap();
        assert!(std::mem::take(&mut c.completed_turn));
        assert_eq!(c.tokens, Some(19));
        assert!(!c.busy());
        assert_eq!(c.messages.last().unwrap(), "Codex   ok");
        c.submit("continue".into()).unwrap();
        assert_eq!(receive()["method"], "thread/resume");
        send(
            json!({"id":5,"result":{"thread":{"id":"t","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"}}),
        );
        c.poll().unwrap();
        assert_eq!(receive()["method"], "turn/start");
        send(json!({"id":6,"result":{"turn":{"id":"b"}}}));
        c.poll().unwrap();
        c.event(&json!({"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"b","tokenUsage":{"total":{"totalTokens":29},"last":{"totalTokens":10}}}}));
        c.event(&json!({"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"b","tokenUsage":{"total":{"totalTokens":49},"last":{"totalTokens":20}}}}));
        assert_eq!(c.last_tokens, Some(30));
        c.interrupt().unwrap();
        assert_eq!(receive()["params"], json!({"threadId":"t","turnId":"b"}));
        send(
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"b","status":"interrupted"}}}),
        );
        c.poll().unwrap();
        assert!(!c.busy());
        assert!(!c.completed_turn);
        assert!(requests.try_recv().is_err());
    }
    #[test]
    fn session_search_and_fork_are_project_bound_and_never_submit_a_turn() {
        let (io, requests, replies) = Transport::test_pair();
        let mut client = Client::connect("project".into(), io).unwrap();
        let receive = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        receive();
        replies.send(Ok(json!({"id":1,"result":{}}))).unwrap();
        replies
            .send(Ok(json!({"id":2,"result":{"data":[]}})))
            .unwrap();
        client.poll().unwrap();
        receive();
        receive();
        client.search_sessions("  작업  ").unwrap();
        let params = &receive()["params"];
        assert_eq!(params["searchTerm"], "작업");
        assert_eq!(params["cwd"], "project");
        replies.send(Ok(json!({"id":3,"result":{"data":[{"id":"a","cwd":"project"},{"id":"x","cwd":"elsewhere"}]}}))).unwrap();
        client.poll().unwrap();
        assert_eq!(client.sessions.len(), 1);
        client.selected = Some("a".into());
        assert!(client.fork_selected("x").is_err());
        client.fork_selected("a").unwrap();
        assert!(client.fork_selected("a").is_err());
        let fork = receive();
        assert_eq!(fork["method"], "thread/fork");
        assert_eq!(fork["params"]["sandbox"], "read-only");
        replies.send(Ok(json!({"id":4,"result":{"thread":{"id":"b","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"}}))).unwrap();
        client.poll().unwrap();
        assert_eq!(client.selected(), Some("b"));
        assert_eq!(receive()["method"], "thread/turns/list");
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn session_pages_preserve_search_project_and_selection() {
        let (io, requests, replies) = Transport::test_pair();
        let mut c = Client::connect("project".into(), io).unwrap();
        let recv = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        let reply =
            |id: u64, result: Value| replies.send(Ok(json!({"id":id,"result":result}))).unwrap();
        recv();
        reply(1, json!({}));
        c.poll().unwrap();
        recv();
        recv();
        reply(2, json!({"data":[]}));
        c.poll().unwrap();
        c.selected = Some("current".into());
        c.search_sessions(" 작업 ").unwrap();
        recv();
        reply(
            3,
            json!({"data":[{"id":"one","cwd":"project"}],"nextCursor":"page2"}),
        );
        c.poll().unwrap();
        assert!(c.more_sessions("other").is_err());
        assert!(requests.try_recv().is_err());
        c.more_sessions("작업").unwrap();
        let q = recv();
        assert_eq!(q["params"]["cursor"], "page2");
        assert_eq!(q["params"]["searchTerm"], "작업");
        assert_eq!(q["params"]["cwd"], "project");
        reply(
            4,
            json!({"data":[{"id":"one","cwd":"project"},{"id":"foreign","cwd":"other"},{"id":"two","cwd":"project"}],"nextCursor":"page2"}),
        );
        c.poll().unwrap();
        assert_eq!(
            c.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert!(!c.has_more_sessions("작업"));
        assert_eq!(c.selected(), Some("current"));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn saved_lookup_follows_only_bounded_distinct_project_pages() {
        for (cursors, found) in [
            (vec!["a", "b", "c"], true),
            (vec!["a", "b", "a"], false),
            (vec!["a", "b", "c", "d", "e"], false),
        ] {
            let (io, requests, replies) = Transport::test_pair();
            let mut client = Client::connect("project".into(), io).unwrap();
            let recv = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(recv()["method"], "initialize");
            client.reopen_saved("saved".into()).unwrap();
            replies.send(Ok(json!({"id":1,"result":{}}))).unwrap();
            client.poll().unwrap();
            assert_eq!(recv()["method"], "initialized");
            let mut prior = None;
            for (i, token) in cursors.iter().enumerate() {
                let page = recv();
                assert_eq!(page["method"], "thread/list");
                assert_eq!(page["params"]["cwd"], "project");
                assert_eq!(page["params"]["cursor"].as_str(), prior);
                let cwd = if found && i + 1 == cursors.len() {
                    "project"
                } else {
                    "other"
                };
                replies.send(Ok(json!({"id":page["id"],"result":{"data":[{"id":"saved","cwd":cwd}],"nextCursor":token}}))).unwrap();
                client.poll().unwrap();
                prior = Some(*token);
            }
            if found {
                let read = recv();
                assert_eq!(read["method"], "thread/read");
                assert_eq!(read["params"]["threadId"], "saved");
            } else {
                assert!(!client.busy());
                assert!(client.status.contains("missing"));
            }
            assert!(requests.try_recv().is_err());
        }
    }
    #[test]
    fn reopen_is_one_shot_project_bound_and_read_only() {
        let (io, requests, replies) = Transport::test_pair();
        let mut client = Client::connect("project".into(), io).unwrap();
        let receive = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        let reply =
            |id: u64, result: Value| replies.send(Ok(json!({"id":id,"result":result}))).unwrap();
        assert_eq!(receive()["method"], "initialize");
        assert!(client.reopen_saved("../bad".into()).is_err());
        client.reopen_saved("saved".into()).unwrap();
        assert!(client.reopen_saved("repeat".into()).is_err());
        reply(1, json!({}));
        client.poll().unwrap();
        assert_eq!(receive()["method"], "initialized");
        assert_eq!(receive()["method"], "thread/list");
        reply(2, json!({"data":[{"id":"saved","cwd":"other"}]}));
        client.poll().unwrap();
        assert!(client.status.contains("missing"));
        assert!(requests.try_recv().is_err());
        let list = json!({"data":[{"id":"saved","cwd":"project"}]});
        client.refresh().unwrap();
        assert_eq!(receive()["method"], "thread/list");
        reply(3, list.clone());
        client.poll().unwrap();
        assert!(requests.try_recv().is_err());
        client.reopen_saved("saved".into()).unwrap();
        assert_eq!(receive()["method"], "thread/list");
        reply(4, list.clone());
        client.poll().unwrap();
        let read = receive();
        assert_eq!(read["method"], "thread/read");
        assert_eq!(read["params"]["threadId"], "saved");
        replies
            .send(Ok(json!({"id":5,"error":{"message":"expired"}})))
            .unwrap();
        client.poll().unwrap();
        assert!(client.selected().is_none());
        assert!(requests.try_recv().is_err());
        client.reopen_saved("saved".into()).unwrap();
        assert_eq!(receive()["method"], "thread/list");
        reply(6, list);
        reply(7, json!({"thread":{"id":"saved","cwd":"project"}}));
        reply(
            8,
            json!({"data":[{"items":[{"type":"agentMessage","text":"restored"}]}]}),
        );
        client.poll().unwrap();
        assert_eq!(receive()["method"], "thread/read");
        assert_eq!(receive()["method"], "thread/turns/list");
        assert_eq!(client.selected(), Some("saved"));
        assert!(client.messages[0].contains("restored"));
        assert!(!client.busy() && client.accepted_prompt.is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn pages_are_bound_to_the_validated_project_and_prepend_in_time_order() {
        let (transport, requests, replies) = Transport::test_pair();
        let mut client = Client::connect("project".into(), transport).unwrap();
        for frame in [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"data":[{"id":"t","cwd":"project"}]}}),
        ] {
            replies.send(Ok(frame)).unwrap();
        }
        client.poll().unwrap();
        while requests.try_recv().is_ok() {}
        let receive = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        client.read("t".into()).unwrap();
        assert_eq!(receive()["params"]["includeTurns"], false);
        replies
            .send(Ok(
                json!({"id":3,"result":{"thread":{"id":"t","cwd":"project"}}}),
            ))
            .unwrap();
        client.poll().unwrap();
        let page = receive();
        assert_eq!(page["method"], "thread/turns/list");
        assert_eq!(page["params"]["sortDirection"], "desc");
        let turn = |t: &str| json!({"items":[{"type":"agentMessage","text":t}]});
        replies
            .send(Ok(
                json!({"id":4,"result":{"data":[turn("3"),turn("2")],"nextCursor":"older"}}),
            ))
            .unwrap();
        client.poll().unwrap();
        client.read_older().unwrap();
        assert_eq!(receive()["params"]["cursor"], "older");
        replies
            .send(Err(io::ErrorKind::InvalidData.into()))
            .unwrap();
        replies
            .send(Ok(json!({"id":5,"result":{"data":[turn("1")]}})))
            .unwrap();
        client.poll().unwrap();
        assert_eq!(client.messages, ["Codex   1", "Codex   2", "Codex   3"]);
        assert!(!client.has_older());
        client.submit("next".into()).unwrap();
        assert_eq!(receive()["params"]["excludeTurns"], true);
        assert_eq!(client.messages.len(), 3);
    }
    #[test]
    fn failed_history_after_fork_never_replays_creation_or_claims_preserved_text() {
        for mode in 0..3 {
            let (io, requests, replies) = Transport::test_pair();
            let mut c = Client::connect("project".into(), io).unwrap();
            requests.try_recv().unwrap();
            c.pending = None;
            c.connected = true;
            c.selected = Some("old".into());
            c.messages.push("old conversation".into());
            c.result(Action::Fork("old".into()),&json!({"thread":{"id":"fork","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"})).unwrap();
            let page = serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
            let id = &page["id"];
            match mode {
                0=>replies.send(Ok(json!({"id":id,"error":{"message":"unavailable"}}))).unwrap(),
                1=>c.pending.as_mut().unwrap().2=Instant::now()-Duration::from_secs(46),
                _=>replies.send(Ok(json!({"id":id,"result":{"data":[{"items":vec![json!({"type":"agentMessage","text":"x"});2001]}]}}))).unwrap()
            }
            c.poll().unwrap();
            assert!(c.connected && !c.busy() && c.messages.is_empty());
            assert_eq!(c.selected(), Some("fork"));
            assert!(c.status.starts_with("History") && !c.status.contains("preserved"));
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn stale_or_oversize_pages_preserve_history_and_do_not_loop() {
        let (io, _requests, _replies) = Transport::test_pair();
        let mut client = Client::connect("project".into(), io).unwrap();
        client.selected = Some("t".into());
        client.older = Some("cursor".into());
        client.messages = vec!["visible".into(); 2000];
        let response = json!({"data":[{"items":[{"type":"agentMessage","text":"extra"}]}]});
        client
            .result(Action::Turns("t".into(), Some("wrong".into())), &response)
            .unwrap();
        assert!(client.has_older());
        client
            .result(Action::Turns("t".into(), Some("cursor".into())), &response)
            .unwrap();
        assert!(!client.has_older());
        assert_eq!(client.messages.len(), 2000);
        assert_eq!(client.messages[0], "visible");
    }

    #[test]
    fn rejected_prompt_is_not_recorded_and_oversize_read_recovers() {
        let (io, _requests, replies) = Transport::test_pair();
        let mut c = Client::connect("project".into(), io).unwrap();
        for v in [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"data":[]}}),
        ] {
            replies.send(Ok(v)).unwrap()
        }
        c.poll().unwrap();
        c.submit("secret draft".into()).unwrap();
        replies.send(Ok(json!({"id":3,"result":{"thread":{"id":"t","cwd":"project"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"}}))).unwrap();
        replies
            .send(Ok(json!({"id":4,"error":{"message":"Quota exceeded"}})))
            .unwrap();
        c.poll().unwrap();
        assert!(c.accepted_prompt.is_none() && c.messages.is_empty() && c.sessions.is_empty());
        c.refresh().unwrap();
        replies
            .send(Ok(
                json!({"id":5,"result":{"data":[{"id":"a","cwd":"project"}]}}),
            ))
            .unwrap();
        c.poll().unwrap();
        c.read("a".into()).unwrap();
        replies
            .send(Err(io::ErrorKind::InvalidData.into()))
            .unwrap();
        c.poll().unwrap();
        assert!(c.busy());
        c.pending.as_mut().unwrap().2 = Instant::now() - Duration::from_secs(46);
        c.poll().unwrap();
        assert!(!c.busy() && c.connected);
        c.refresh().unwrap();
    }
    #[test]
    fn workspace_approval_is_exact_scoped_and_single_use() {
        let (transport, requests, replies) = Transport::test_pair();
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let mut c = Client::connect(root.clone(), transport).unwrap();
        let recv = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        recv();
        for msg in [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"data":[]}}),
        ] {
            replies.send(Ok(msg)).unwrap();
        }
        c.poll().unwrap();
        recv();
        recv();
        c.work("task".into()).unwrap();
        let req = recv();
        assert_eq!(req["params"]["approvalPolicy"], "untrusted");
        replies.send(Ok(json!({"id":3,"result":{"thread":{"id":"t","cwd":root},"sandbox":{"type":"workspaceWrite","networkAccess":false},"approvalsReviewer":"user","approvalPolicy":"untrusted"}}))).unwrap();
        c.poll().unwrap();
        assert_eq!(recv()["method"], "turn/start");
        replies
            .send(Ok(json!({"id":4,"result":{"turn":{"id":"a"}}})))
            .unwrap();
        let request = json!({"id":"x","method":"item/commandExecution/requestApproval","params":{"threadId":"t","turnId":"a","command":"cargo test","cwd":root}});
        replies.send(Ok(request.clone())).unwrap();
        c.poll().unwrap();
        let patch = json!({"method":"item/started","params":{"threadId":"t","turnId":"a","item":{"type":"fileChange","id":"f","changes":[{"path":"example.rs","kind":{"type":"add"},"diff":"+safe"}]}}});
        c.event(&patch);
        let file_request = json!({"id":"patch","method":"item/fileChange/requestApproval","params":{"threadId":"t","turnId":"a","itemId":"f"}});
        c.approval_request(&file_request).unwrap();
        assert_eq!(c.approvals.len(), 1);
        replies
            .send(Err(io::ErrorKind::InvalidData.into()))
            .unwrap();
        c.poll().unwrap();
        assert!(c.connected && c.running());
        let selected = c.approval.clone().unwrap();
        assert!(requests.try_recv().is_err());
        c.decide(&selected, true).unwrap();
        assert_eq!(recv()["result"]["decision"], "accept");
        assert!(c.decide(&selected, true).is_err());
        let queued = c.approval.clone().unwrap();
        assert!(queued.command.contains("+safe"));
        c.decide(&queued, false).unwrap();
        assert_eq!(recv()["result"]["decision"], "decline");
        let mut other = request;
        other["params"]["threadId"] = json!("other");
        c.approval_request(&other).unwrap();
        assert_eq!(recv()["result"]["decision"], "decline");
        assert!(c.approval.is_none());
    }
    #[test]
    fn lost_approval_transport_expires_pending_requests() {
        let (io, requests, _replies) = Transport::test_pair();
        let mut c = Client::connect("project".into(), io).unwrap();
        drop(requests);
        c.connected = true;
        c.turn = Some("t".into());
        let approval = Approval {
            instance: 0,
            kind: RequestKind::Command,
            id: json!("id"),
            command: "private".into(),
            directory: "project".into(),
            reason: String::new(),
        };
        c.approval = Some(approval.clone());
        c.approvals.push_back(approval.clone());
        assert_eq!(
            c.decide(&approval, true).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(c.approval.is_none() && c.approvals.is_empty() && !c.connected);
        assert!(
            c.decide(&approval, true)
                .unwrap_err()
                .to_string()
                .contains("expired")
        );
    }
    #[test]
    fn clipboard_binds_the_answer_to_its_thread_and_checks_current_permissions() {
        let root = std::env::temp_dir().join(format!("kw-clipboard-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let (transport, _requests, _replies) = Transport::test_pair();
        let mut c = Client::connect(root.canonicalize().unwrap(), transport).unwrap();
        c.selected = Some("a".into());
        c.messages = vec![
            "You   private".into(),
            "Codex   답변".into(),
            "Codex   API_KEY=example".into(),
        ];
        let read = |index, expected, thread| c.answer_for_clipboard(index, expected, Some(thread));
        assert_eq!(read(1, "Codex   답변", "a").unwrap(), "답변");
        assert!(read(1, "Codex   답변", "b").is_err());
        assert!(read(0, "You   private", "a").is_err());
        assert!(read(2, "Codex   API_KEY=example", "a").is_err());
        assert!(read(1, "Codex   stale", "a").is_err());
        crate::policy::Rules::load(&root)
            .unwrap()
            .toggle(crate::policy::Action::Transfer)
            .unwrap();
        assert!(read(1, "Codex   답변", "a").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn wrong_policy_preserves_session_and_does_not_send() {
        let (transport, requests, _) = Transport::test_pair();
        let mut client = Client::connect("root".into(), transport).unwrap();
        requests.try_recv().unwrap();
        client.pending = None;
        client.connected = true;
        client.editing = true;
        client.selected = Some("old".into());
        client.result(Action::Start("don't send".into(),None),&json!({"thread":{"cwd":"root","id":"new"},"sandbox":{"type":"workspaceWrite","networkAccess":true},"approvalPolicy":"untrusted","approvalsReviewer":"user"})).unwrap();
        assert!(client.connected && !client.busy());
        assert_eq!(client.selected(), Some("old"));
        assert!(requests.try_recv().is_err());
    }
    #[test]
    fn scopes_threads_and_never_guesses_usage() {
        let data = json!({"data":[{"id":"ok","cwd":"project","preview":"local"},{"id":"other","cwd":"elsewhere"}]});
        let items = sessions(Path::new("project"), &data);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "ok");
        assert_eq!(AccountLimits::default().display(100), "Usage unavailable");
    }
    #[test]
    fn quota_notifications_require_a_read_and_expire_on_account_change() {
        let (io, requests, replies) = Transport::test_pair();
        let mut c = Client::connect("project".into(), io).unwrap();
        let next = || serde_json::from_slice::<Value>(&requests.try_recv().unwrap()).unwrap();
        let send = |v| replies.send(Ok(v)).unwrap();
        let update = json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":70}}}});
        send(json!({"id":next()["id"],"result":{}}));
        c.poll().unwrap();
        assert_eq!(next()["method"], "initialized");
        send(json!({"id":next()["id"],"result":{"data":[]}}));
        send(update.clone());
        c.poll().unwrap();
        assert_eq!(c.limits(), "Usage not requested");
        c.usage().unwrap();
        let request = next();
        assert_eq!(request["method"], "account/rateLimits/read");
        send(json!({"id":request["id"],"result":{"rateLimits":{"primary":{"usedPercent":44}}}}));
        c.poll().unwrap();
        assert!(c.limits().contains("56% left"));
        send(update);
        c.poll().unwrap();
        assert!(c.limits().contains("30% left"));
        send(
            json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":100}}}}),
        );
        c.poll().unwrap();
        assert!(c.quota_reached());
        assert!(c.submit("blocked".into()).is_err());
        assert!(requests.try_recv().is_err());
        c.usage().unwrap();
        send(json!({"id":next()["id"],"error":{"message":"offline"}}));
        c.poll().unwrap();
        assert!(c.quota_reached());
        c.usage().unwrap();
        send(json!({"method":"account/updated","params":{}}));
        send(json!({"id":next()["id"],"result":{"rateLimits":{"primary":{"usedPercent":99}}}}));
        c.poll().unwrap();
        assert_eq!(c.limits(), "Usage not requested");
        assert!(!c.busy());
        assert!(!c.quota_reached());
    }
    #[test]
    fn quota_updates_keep_other_windows_separate_and_expire() {
        let mut limits = AccountLimits::default();
        limits.update(&json!({"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":25,"windowDurationMins":300,"resetsAt":3700},"secondary":{"usedPercent":90,"windowDurationMins":10080}}}}),true);
        assert_eq!(
            limits.display(100),
            "5h · 25% used · 75% left · resets in 1h 0m    7d · 90% used · 10% left"
        );
        limits.update(
            &json!({"rateLimits":{"limitId":"other","primary":{"usedPercent":0}}}),
            false,
        );
        limits.update(&json!({"rateLimits":{"primary":{"usedPercent":40,"resetsAt":null},"secondary":{"usedPercent":100}}}),false);
        assert_eq!(
            limits.display(3700),
            "5h · refresh usage    7d · 100% used · 0% left"
        );
        limits.update(&json!({"rateLimits":{"primary":{"usedPercent":101}}}), true);
        assert_eq!(limits.display(100), "Usage unavailable");
    }
    #[test]
    fn approvals_are_never_auto_accepted() {
        let result = deny(
            &json!("req-1"),
            &json!({"method":"item/commandExecution/requestApproval"}),
        );
        assert_eq!(result["id"], "req-1");
        assert_eq!(result["result"]["decision"], "decline");
    }
}

#[cfg(test)]
mod installed {
    use super::*;
    fn wait(client: &mut Client) {
        let until = Instant::now() + Duration::from_secs(95);
        while client.busy() {
            client.poll().unwrap();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    #[ignore = "requires configured local Codex account, reads sessions and account limits"]
    fn project_and_limits() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let mut client = Client::open(&root).unwrap();
        wait(&mut client);
        assert!(client.connected && client.status.starts_with("Connected"));
        println!("Project sessions: {}", client.sessions.len());
        client.usage().unwrap();
        wait(&mut client);
        println!(
            "Account usage available: {}",
            client.limits().contains("% used")
        );
        if let Some(item) = client.sessions.first() {
            let id = item.id.clone();
            client.read(id.clone()).unwrap();
            wait(&mut client);
            assert_eq!(client.selected(), Some(id.as_str()));
            println!("Conversation loaded: {}", !client.messages.is_empty());
        }
    }
}
