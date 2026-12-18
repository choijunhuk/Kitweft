//! Headless, one-shot CLI adapters. Only an explicit prompt starts a process.
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const MAX_PROMPT: usize = 64 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Provider {
    Claude,
    Gemini,
    OpenCode,
    Aider,
    Antigravity,
    Ollama,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
            Self::OpenCode => "OpenCode",
            Self::Aider => "Aider",
            Self::Antigravity => "Antigravity",
            Self::Ollama => "Ollama",
        }
    }

    fn binary(self) -> Option<&'static str> {
        Some(match self {
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::OpenCode => "opencode",
            Self::Aider => "aider",
            Self::Antigravity => "agy",
            Self::Ollama => return None,
        })
    }

    pub fn available(self, workspace: &Path) -> bool {
        self == Self::Ollama || find_binary(self, workspace).is_ok()
    }

    pub fn check_model(self, model: &str) -> io::Result<()> {
        let valid = if self == Self::Ollama {
            crate::ollama::valid_model(model)
        } else if model.is_empty() {
            true
        } else {
            model.len() <= 100
                && model.as_bytes()[0].is_ascii_alphanumeric()
                && model.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || b"._-/".contains(&b)
                        || (b == b':' && matches!(self, Self::OpenCode | Self::Aider))
                })
                && model
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."))
                && (self != Self::OpenCode || model.contains('/'))
        };
        if valid && !model.split(['/', ':']).any(crate::memory::sensitive) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                match self {
                    Self::Ollama => "Enter an installed Ollama model name",
                    Self::OpenCode => "Use provider/model or leave blank for the CLI default",
                    _ => "Invalid model identifier",
                },
            ))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub cost_partial: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultData {
    pub run_id: Option<i64>,
    pub text: String,
    pub usage: Usage,
}

pub fn ollama_models(workspace: &Path) -> io::Result<Vec<String>> {
    ollama_models_for(workspace, crate::policy::Actor::User)
}
pub fn ollama_models_for(workspace: &Path, actor: crate::policy::Actor) -> io::Result<Vec<String>> {
    let root = workspace.canonicalize()?;
    crate::policy::check_for(&root, actor, crate::policy::Action::Agent)?;
    crate::policy::check_for(&root, actor, crate::policy::Action::Transfer)?;
    crate::ollama::models(crate::ollama::PORT, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeStatus {
    Allowed,
    Warning,
    Rejected,
}

#[derive(Clone, Copy, Debug)]
pub struct ClaudeLimit {
    pub status: ClaudeStatus,
    pub remaining_percent: Option<u8>,
    pub resets_at: Option<i64>,
    observed: Instant,
}
impl ClaudeLimit {
    pub fn fresh(&self, now: i64) -> bool {
        self.observed.elapsed() < Duration::from_secs(300) && self.resets_at.is_none_or(|t| t > now)
    }
    fn from_event(info: &Value) -> Option<Self> {
        let status = match info["status"].as_str()? {
            "allowed" => ClaudeStatus::Allowed,
            "allowed_warning" => ClaudeStatus::Warning,
            "rejected" => ClaudeStatus::Rejected,
            _ => return None,
        };
        let remaining_percent = info["utilization"]
            .as_f64()
            .filter(|v| (0.0..=1.0).contains(v))
            .map(|v| 100 - (v * 100.).round() as u8);
        let resets_at = info["resetsAt"].as_i64().filter(|t| *t > 0);
        Some(Self {
            status,
            remaining_percent,
            resets_at,
            observed: Instant::now(),
        })
    }
}

/// One workspace window owns this observation, shared across its direct and role requests.
#[derive(Clone, Default)]
pub struct ClaudeQuota(std::sync::Arc<std::sync::Mutex<LastRequest>>);

#[derive(Default)]
struct LastRequest {
    started: Option<Instant>,
    limit: Option<ClaudeLimit>,
}
impl ClaudeQuota {
    pub fn snapshot(&self, now: i64) -> Option<ClaudeLimit> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .limit
            .filter(|q| q.fresh(now))
    }
    pub fn finish(&self, run: &Run) {
        if run.provider == Provider::Claude && run.finished {
            self.update(run.started, run.claude_limit());
        }
    }
    fn update(&self, started: Instant, limit: Option<ClaudeLimit>) {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Parallel roles may finish in reverse order. A stale completion cannot clear a newer rejection.
        if last.started.is_none_or(|t| started >= t) {
            *last = LastRequest {
                started: Some(started),
                limit,
            };
        }
    }
}

// Keep only the final result and numerical limit fields, never the verbose transcript.
fn claude_result(
    reader: impl Read,
    limit: &std::sync::OnceLock<ClaudeLimit>,
) -> io::Result<Vec<u8>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Claude Code event stream",
        )
    };
    let mut answer = None;
    let mut latest = None;
    use std::io::BufRead;
    let mut stream = io::BufReader::new(reader);
    let mut line = Vec::new();
    let mut total = 0;
    let mut legacy = false;
    loop {
        line.clear();
        let n = stream
            .by_ref()
            .take((2 * MAX_OUTPUT + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        total += n;
        if n > 2 * MAX_OUTPUT || total > 8 * MAX_OUTPUT {
            return Err(io::Error::other("Claude event stream exceeds safety limit"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if legacy {
            return Err(invalid());
        }
        let event: Value = serde_json::from_slice(&line).map_err(|_| invalid())?;
        match event["type"].as_str() {
            Some("rate_limit_event") => {
                latest = ClaudeLimit::from_event(&event["rate_limit_info"]);
                continue;
            }
            Some("result") => (),
            Some(_) => continue,
            None if n == total
                && (event.get("result").is_some() || event.get("is_error").is_some()) =>
            {
                legacy = true
            }
            None => return Err(invalid()),
        }
        if answer.is_some() {
            return Err(invalid());
        }
        while line.last().is_some_and(u8::is_ascii_whitespace) {
            line.pop();
        }
        if line.len() > MAX_OUTPUT {
            return Err(io::Error::other("provider output exceeds 4 MiB"));
        }
        answer = Some(std::mem::take(&mut line));
    }
    if let Some(snapshot) = latest {
        let _ = limit.set(snapshot);
    }
    answer.ok_or_else(invalid)
}

enum Worker {
    Cli(Child, PathBuf),
    Local(std::sync::Arc<std::sync::Mutex<crate::ollama::Connection>>),
}

pub struct Run {
    pub(crate) failed_usage: Usage,
    claude_limit: std::sync::Arc<std::sync::OnceLock<ClaudeLimit>>,
    project: Option<i64>,
    pub(crate) run_id: Option<i64>,
    provider: Provider,
    worker: Worker,
    output: Receiver<io::Result<Vec<u8>>>,
    started: Instant,
    finished: bool,
    exit: Option<(bool, Instant)>,
    ready_output: Option<io::Result<Vec<u8>>>,
}

impl Run {
    /// Start a new read-only one-shot request with the provider's existing login.
    pub fn start(provider: Provider, workspace: &Path, prompt: &str) -> io::Result<Self> {
        Self::start_model(provider, workspace, prompt, "")
    }
    pub fn start_model(
        provider: Provider,
        workspace: &Path,
        prompt: &str,
        model: &str,
    ) -> io::Result<Self> {
        Self::start_as(
            provider,
            workspace,
            prompt,
            model,
            crate::policy::Actor::User,
        )
    }
    pub(crate) fn start_as(
        provider: Provider,
        workspace: &Path,
        prompt: &str,
        model: &str,
        actor: crate::policy::Actor,
    ) -> io::Result<Self> {
        let workspace = workspace.canonicalize()?;
        if !workspace.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "workspace must be a directory",
            ));
        }
        crate::policy::check_for(&workspace, actor, crate::policy::Action::Agent)?;
        crate::policy::check_for(&workspace, actor, crate::policy::Action::Transfer)?;
        let db = crate::usage::Ledger::local()?;
        db.check_limit()?;
        let mut run = if provider == Provider::Ollama {
            Self::local(prompt, model, crate::ollama::PORT, workspace.clone(), actor)?
        } else {
            Self::launch(provider, prompt, find_binary(provider, &workspace)?, model)?
        };
        let project = crate::usage::project_id(&workspace);
        run.project = Some(project);
        run.run_id = db.start_run(project, source(provider)).ok();
        Ok(run)
    }

    #[cfg(all(test, unix))]
    fn start_binary(provider: Provider, prompt: &str, binary: PathBuf) -> io::Result<Self> {
        Self::launch(provider, prompt, binary, "")
    }
    fn local(
        prompt: &str,
        model: &str,
        port: u16,
        workspace: PathBuf,
        actor: crate::policy::Actor,
    ) -> io::Result<Self> {
        use std::sync::{Arc, Mutex};
        let model = model.trim();
        Provider::Ollama.check_model(model)?;
        validate_prompt(prompt)?;
        let model = model.to_owned();
        let body =
            serde_json::to_vec(&serde_json::json!({"model":model,"prompt":prompt,"stream":false}))?;
        let (tx, output) = mpsc::channel();
        let state = Arc::new(Mutex::new(crate::ollama::Connection::Starting));
        let worker = Worker::Local(state.clone());
        std::thread::Builder::new()
            .name("kitweft-ollama".into())
            .spawn(move || {
                let result =
                    crate::ollama::require_local(port, &model, Some(&state)).and_then(|()| {
                        crate::policy::check_for(&workspace, actor, crate::policy::Action::Agent)?;
                        crate::policy::check_for(
                            &workspace,
                            actor,
                            crate::policy::Action::Transfer,
                        )?;
                        crate::ollama::request(
                            port,
                            crate::ollama::Request::Generate(&body, &state),
                        )
                    });
                let _ = tx.send(result);
            })?;
        Ok(Self {
            project: None,
            run_id: None,
            provider: Provider::Ollama,
            worker,
            output,
            started: Instant::now(),
            finished: false,
            exit: None,
            ready_output: None,
            failed_usage: Usage::default(),
            claude_limit: Default::default(),
        })
    }
    fn launch(provider: Provider, prompt: &str, binary: PathBuf, model: &str) -> io::Result<Self> {
        provider.check_model(model)?;
        validate_prompt(prompt)?;
        let mut command = Command::new(binary);
        let payload = if matches!(
            provider,
            Provider::OpenCode | Provider::Antigravity | Provider::Aider
        ) {
            crate::other_models::configure(&mut command, provider, prompt)?
        } else {
            prompt.as_bytes().to_vec()
        };
        let scratch = scratch_dir()?;
        command
            .current_dir(&scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("CI", "1")
            .env("NO_BROWSER", "1")
            .env(
                "BROWSER",
                if cfg!(windows) {
                    "NUL"
                } else {
                    "/usr/bin/false"
                },
            )
            .env("NO_COLOR", "1")
            .env("TERM", "dumb");
        match provider {
            Provider::OpenCode | Provider::Antigravity | Provider::Aider | Provider::Ollama => {}
            Provider::Claude => {
                command.args([
                    "--print",
                    "--input-format",
                    "text",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--safe-mode",
                    "--restricted",
                    "--strict-mcp-config",
                    "--tools",
                    "",
                    "--permission-mode",
                    "plan",
                    "--permission-prompts",
                    "none",
                    "--no-chrome",
                    "--no-session-persistence",
                ]);
            }
            Provider::Gemini => {
                command.args([
                    "--prompt",
                    "",
                    "--output-format",
                    "json",
                    "--approval-mode",
                    "plan",
                ]);
            }
        }
        if !model.is_empty() {
            command.args(["--model", model]);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = fs::remove_dir(&scratch);
                return Err(error);
            }
        };
        let mut stdin = child.stdin.take().expect("piped stdin");
        let prompt = payload;
        std::thread::spawn(move || {
            let _ = stdin.write_all(&prompt);
        });
        let claude_limit = std::sync::Arc::new(std::sync::OnceLock::new());
        let limit = claude_limit.clone();
        let mut stdout = child.stdout.take().expect("piped stdout");
        let (sender, output) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            if provider == Provider::Claude {
                let _ = sender.send(claude_result(stdout, &limit));
                return;
            }
            let mut bytes = Vec::new();
            let result = stdout
                .by_ref()
                .take((MAX_OUTPUT + 1) as u64)
                .read_to_end(&mut bytes);
            let result = match result {
                Ok(_) if bytes.len() > MAX_OUTPUT => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "provider output exceeds 4 MiB",
                )),
                Ok(_) => Ok(bytes),
                Err(error) => Err(error),
            };
            let _ = sender.send(result);
        });
        Ok(Self {
            project: None,
            run_id: None,
            provider,
            worker: Worker::Cli(child, scratch),
            claude_limit,
            output,
            started: Instant::now(),
            finished: false,
            exit: None,
            ready_output: None,
            failed_usage: Usage::default(),
        })
    }

    pub fn claude_limit(&self) -> Option<ClaudeLimit> {
        self.claude_limit.get().copied()
    }

    /// Poll without waiting for the provider. Keep the group leader unreaped until cleanup.
    pub fn poll(&mut self) -> io::Result<Option<ResultData>> {
        if self.finished {
            return Ok(None);
        }
        if self.ready_output.is_none() {
            match self.output.try_recv() {
                Ok(result) => self.ready_output = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "provider output missing",
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.exit.is_none() {
            let done = match &mut self.worker {
                Worker::Cli(child, _) => probe_exit(child)?,
                Worker::Local(_) => self.ready_output.is_some().then_some(true),
            };
            self.exit = done.map(|success| (success, Instant::now()));
        }
        if let Some((success, _)) = self.exit
            && self.ready_output.is_some()
        {
            let output = self.ready_output.take().expect("checked output");
            let stopped = self.reap();
            self.finished = true;
            let parsed = output
                .as_ref()
                .ok()
                .map(|bytes| decode(self.provider, bytes));
            let usage = parsed
                .as_ref()
                .and_then(|result| result.as_ref().ok().map(|(_, usage)| usage.clone()))
                .unwrap_or_default();
            let completed = success && stopped.is_ok() && matches!(&parsed, Some(Ok((Ok(_), _))));
            if !completed {
                self.failed_usage = usage.clone();
            }
            let recorded = if let Some(project) = self.project {
                let status = if completed { "completed" } else { "failed" };
                crate::usage::Ledger::local()
                    .and_then(|db| record(&db, project, self.provider, &usage, self.run_id, status))
                    .is_ok()
            } else {
                true
            };
            stopped?;
            if !success {
                return Err(io::Error::other(format!(
                    "{} exited unsuccessfully{}",
                    self.provider.label(),
                    if recorded {
                        ""
                    } else {
                        " · usage could not be recorded"
                    }
                )));
            }
            let (text, usage) = match parsed {
                Some(result) => result?,
                None => return Err(output.unwrap_err()),
            };
            let mut answer = ResultData {
                run_id: self.run_id,
                text: text?,
                usage,
            };
            if !recorded {
                answer
                    .text
                    .push_str("\n[Usage unavailable · this response could not be recorded]");
            }
            return Ok(Some(answer));
        }
        if self
            .exit
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(250))
            && let Worker::Cli(child, _) = &mut self.worker
        {
            Self::kill_group(child)?;
        }
        if self.started.elapsed() > TIMEOUT {
            self.end_early("timeout")?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "provider did not finish within 120 seconds",
            ));
        }
        Ok(None)
    }

    #[cfg(unix)]
    fn kill_group(child: &mut Child) -> io::Result<()> {
        // The leader remains our unreaped child, so this PGID cannot be reused.
        let result = unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH)
                && !(cfg!(target_os = "macos")
                    && error.raw_os_error() == Some(libc::EPERM)
                    && probe_exit(child)?.is_some())
            {
                return Err(error);
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn kill_group(child: &mut Child) -> io::Result<()> {
        if child.try_wait()?.is_none() {
            child.kill()?;
        }
        Ok(())
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.end_early("interrupted")
    }

    fn end_early(&mut self, status: &str) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        self.reap()?;
        if let Some(project) = self.project {
            record(
                &crate::usage::Ledger::local()?,
                project,
                self.provider,
                &Usage::default(),
                self.run_id,
                status,
            )?;
        }
        Ok(())
    }

    fn reap(&mut self) -> io::Result<()> {
        if !self.finished {
            match &mut self.worker {
                Worker::Cli(child, _) => {
                    Self::kill_group(child)?;
                    child.wait()?;
                }
                Worker::Local(state) => state
                    .lock()
                    .map_err(|_| io::Error::other("Connection unavailable"))?
                    .stop(),
            }
            self.finished = true;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn probe_exit(child: &mut Child) -> io::Result<Option<bool>> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    let pid = unsafe { info.si_pid() };
    if pid == 0 {
        return Ok(None);
    }
    Ok(Some(
        info.si_code == libc::CLD_EXITED && unsafe { info.si_status() } == 0,
    ))
}

#[cfg(not(unix))]
fn probe_exit(child: &mut Child) -> io::Result<Option<bool>> {
    Ok(child.try_wait()?.map(|status| status.success()))
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.stop();
        if let Worker::Cli(_, scratch) = &self.worker {
            let _ = fs::remove_dir(scratch);
        }
    }
}

fn validate_prompt(prompt: &str) -> io::Result<()> {
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "prompt must be 1 to 65536 bytes",
        ));
    }
    Ok(())
}
pub(crate) fn source(provider: Provider) -> crate::usage::Source {
    match provider {
        Provider::Claude => crate::usage::Source::Claude,
        Provider::Gemini => crate::usage::Source::Gemini,
        Provider::OpenCode => crate::usage::Source::OpenCode,
        Provider::Aider => crate::usage::Source::Aider,
        Provider::Antigravity => crate::usage::Source::Antigravity,
        Provider::Ollama => crate::usage::Source::Ollama,
    }
}
fn record(
    db: &crate::usage::Ledger,
    project: i64,
    provider: Provider,
    usage: &Usage,
    run: Option<i64>,
    status: &str,
) -> io::Result<()> {
    let source = source(provider);
    let tokens = usage
        .input_tokens
        .zip(usage.output_tokens)
        .and_then(|(a, b)| a.checked_add(b));
    if let Some(run) = run {
        db.finish_run(
            project,
            run,
            source,
            status,
            false,
            (tokens, usage.cost_usd, usage.cost_partial),
        )
    } else {
        db.record_for_run(
            project,
            source,
            (tokens, usage.cost_usd, usage.cost_partial),
            None,
        )
    }
}

#[cfg(test)]
fn parse(provider: Provider, bytes: &[u8]) -> io::Result<ResultData> {
    let (text, usage) = decode(provider, bytes)?;
    Ok(ResultData {
        run_id: None,
        text: text?,
        usage,
    })
}

fn decode(provider: Provider, bytes: &[u8]) -> io::Result<(io::Result<String>, Usage)> {
    if matches!(
        provider,
        Provider::Ollama | Provider::OpenCode | Provider::Antigravity | Provider::Aider
    ) {
        return crate::other_models::response(provider, bytes);
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "provider did not return JSON"))?;
    let (key, failed, usage) = match provider {
        Provider::Antigravity | Provider::Aider | Provider::OpenCode | Provider::Ollama => {
            unreachable!()
        }
        Provider::Claude => {
            let fields = &value["usage"];
            let input_tokens = fields["input_tokens"].as_u64().and_then(|input| {
                ["cache_read_input_tokens", "cache_creation_input_tokens"]
                    .iter()
                    .try_fold(input, |sum, key| {
                        sum.checked_add(fields[*key].as_u64().unwrap_or(0))
                    })
            });
            (
                "result",
                value["is_error"] == true,
                Usage {
                    input_tokens,
                    output_tokens: fields["output_tokens"].as_u64(),
                    cost_partial: false,
                    cost_usd: value["total_cost_usd"].as_f64(),
                },
            )
        }
        Provider::Gemini => {
            let sum = |key: &str| {
                let models = value["stats"]["models"].as_object()?;
                if models.is_empty() {
                    return None;
                }
                models
                    .values()
                    .try_fold(0u64, |n, m| n.checked_add(m["tokens"][key].as_u64()?))
            };
            (
                "response",
                value.get("error").is_some_and(|e| !e.is_null()),
                Usage {
                    input_tokens: sum("input"),
                    output_tokens: sum("candidates"),
                    cost_partial: false,
                    cost_usd: None,
                },
            )
        }
    };
    let text = if failed {
        Err(io::Error::other(format!(
            "{} reported an error",
            provider.label()
        )))
    } else {
        value[key]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Missing provider response"))
    };
    Ok((text, usage))
}

fn find_binary(provider: Provider, workspace: &Path) -> io::Result<PathBuf> {
    let name = provider
        .binary()
        .ok_or_else(|| io::Error::other("Provider does not use a CLI"))?;
    let executable = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let name = executable.as_str();
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(
            std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name)),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join(".local/bin").join(name));
    }
    #[cfg(target_os = "macos")]
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        paths.push(Path::new(dir).join(name));
    }
    paths
        .into_iter()
        .find_map(|path| {
            fs::canonicalize(path)
                .ok()
                .filter(|path| path.is_file() && !path.starts_with(workspace))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} CLI unavailable", provider.label()),
            )
        })
}

fn scratch_dir() -> io::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..10 {
        let path = std::env::temp_dir().join(format!(
            "kitweft-provider-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "temporary directory unavailable",
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn older_claude_completion_cannot_clear_newer_rejection() {
        let quota = ClaudeQuota::default();
        let role = quota.clone();
        let now = Instant::now();
        let rejected =
            ClaudeLimit::from_event(&serde_json::json!({"status":"rejected","resetsAt":200}));
        role.update(now, rejected);
        quota.update(now - Duration::from_secs(1), None);
        assert_eq!(quota.snapshot(199).unwrap().status, ClaudeStatus::Rejected);
        assert!(quota.snapshot(200).is_none());
        assert!(ClaudeQuota::default().snapshot(199).is_none());
        quota.update(now + Duration::from_secs(1), None);
        assert!(role.snapshot(199).is_none());
    }

    #[test]
    fn claude_verbose_transcript_does_not_consume_the_answer_budget() {
        let payload = "x".repeat(MAX_OUTPUT / 2 + 1);
        let stream = format!(
            r#"{{"type":"assistant","text":"{payload}"}}
{{"type":"result","result":"{payload}"}}"#
        );
        let raw = claude_result(stream.as_bytes(), &Default::default()).unwrap();
        assert_eq!(
            parse(Provider::Claude, &raw).unwrap().text.len(),
            payload.len()
        );
        let large = format!(r#"{{"type":"result","result":"{payload}{payload}"}}"#);
        assert!(claude_result(large.as_bytes(), &Default::default()).is_err());
    }
    #[test]
    fn claude_stream_keeps_final_cost_and_latest_quota_only() {
        let slot = std::sync::OnceLock::new();
        let events=br#"{"type":"system","private":"hidden"}
{"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}
{"type":"assistant","result":"not a final answer"}
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","utilization":0.81,"resetsAt":200}}
{"type":"result","result":"done","total_cost_usd":0.03,"usage":{"input_tokens":7}}"#;
        let raw = claude_result(events.as_slice(), &slot).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("hidden"));
        let result = parse(Provider::Claude, &raw).unwrap();
        assert_eq!(result.text, "done");
        assert_eq!(result.usage.cost_usd, Some(0.03));
        let limit = slot.get().unwrap();
        assert_eq!(limit.status, ClaudeStatus::Warning);
        assert_eq!(limit.remaining_percent, Some(19));
        assert!(limit.fresh(199) && !limit.fresh(200));
        let rejected = std::sync::OnceLock::new();
        assert!(claude_result(br#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","utilization":19}}"#.as_slice(),&rejected).is_err());
        let mut limit = *rejected.get().unwrap();
        assert_eq!(limit.status, ClaudeStatus::Rejected);
        assert_eq!(limit.remaining_percent, None);
        limit.observed -= Duration::from_secs(301);
        assert!(!limit.fresh(100));
        assert!(
            claude_result(
                br#"{"type":"result"}
{"type":"result"}"#
                    .as_slice(),
                &Default::default()
            )
            .is_err()
        );
    }
    #[test]
    fn model_syntax_is_specific_to_the_destination() {
        use super::Provider::*;
        for provider in [Claude, Gemini, Aider, OpenCode] {
            assert!(provider.check_model("").is_ok());
            for invalid in [
                "--config",
                "../other",
                "a//b",
                "https://example.com",
                "provider/sk-0123456789012345678901234",
                "a b",
                "a\nb",
            ] {
                assert!(
                    provider.check_model(invalid).is_err(),
                    "{provider:?} {invalid}"
                );
            }
        }
        assert!(OpenCode.check_model("model").is_err());
        assert!(OpenCode.check_model("provider/model:tag").is_ok());
        assert!(Aider.check_model("ollama/example:small").is_ok());
        assert!(Ollama.check_model("").is_err());
        assert!(
            Ollama
                .check_model("hf.co/example/long-model-name-GGUF:Q4_K_M")
                .is_ok()
        );
    }

    fn local_fixture() -> (std::net::TcpListener, u16) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }
    fn read_request(
        listener: std::net::TcpListener,
        method: &str,
    ) -> (std::net::TcpStream, Vec<u8>) {
        use std::io::BufRead;
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut reader = std::io::BufReader::new(&mut stream);
        let mut lines = reader.by_ref().lines();
        assert_eq!(lines.next().unwrap().unwrap(), format!("{method} HTTP/1.0"));
        let mut len = None;
        for line in lines {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(size) = line.strip_prefix("Content-Length: ") {
                len = Some(size.parse::<usize>().unwrap());
            }
            assert!(!line.contains("private-prompt"));
        }
        let mut request = vec![0; len.unwrap()];
        reader.read_exact(&mut request).unwrap();
        (stream, request)
    }
    #[test]
    fn native_ollama_list_and_generate_have_separate_payloads_and_usage() {
        let (listener, port) = local_fixture();
        let server = std::thread::spawn(move || {
            let (mut stream, request) = read_request(listener, "GET /api/tags");
            assert!(request.is_empty());
            let rows = r#"{"models":[{"name":"test:latest"},{"name":"alias","remote_host":"external"},{"name":"CLOUD:tag"},{"name":"test:latest"},{"name":"bad name"}]}"#;
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                rows.len(),
                rows
            )
            .unwrap();
        });
        assert_eq!(crate::ollama::models(port, None).unwrap(), ["test:latest"]);
        server.join().unwrap();
        let (listener, port) = local_fixture();
        let server = std::thread::spawn(move || {
            crate::ollama::serve_catalog(&listener, r#"{"models":[{"name":"test:latest"}]}"#);
            let (mut stream, request) = read_request(listener, "POST /api/generate");
            assert_eq!(
                serde_json::from_slice::<Value>(&request).unwrap(),
                serde_json::json!({"model":"test:latest","prompt":"private-prompt 한글","stream":false})
            );
            let answer = r#"{"done":true,"response":"ok","prompt_eval_count":7,"eval_count":4}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                answer.len(),
                answer
            )
            .unwrap();
        });
        let mut run = Run::local(
            "private-prompt 한글",
            "test:latest",
            port,
            std::env::temp_dir(),
            crate::policy::Actor::User,
        )
        .unwrap();
        server.join().unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(answer) = run.poll().unwrap() {
                assert_eq!(answer.text, "ok");
                assert_eq!(
                    (answer.usage.input_tokens, answer.usage.output_tokens),
                    (Some(7), Some(4))
                );
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            Run::local(
                "prompt",
                "test:CLOUD",
                port,
                std::env::temp_dir(),
                crate::policy::Actor::User
            )
            .is_err()
        );
    }
    #[test]
    fn remote_alias_and_missing_model_never_receive_a_prompt() {
        for rows in [
            r#"{"models":[]}"#,
            r#"{"models":[{"name":"test:latest"},{"name":"TEST","remote_model":"vendor"}]}"#,
        ] {
            let (listener, port) = local_fixture();
            let mut run = Run::local(
                "sensitive prompt",
                "test",
                port,
                std::env::temp_dir(),
                crate::policy::Actor::User,
            )
            .unwrap();
            crate::ollama::serve_catalog(&listener, rows);
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match run.poll() {
                    Ok(None) => {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => {
                        assert!(e.to_string().contains("not confirmed local"), "{e}");
                        break;
                    }
                    Ok(Some(_)) => panic!("Unexpected generation"),
                }
            }
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }
    #[test]
    fn stop_during_model_check_closes_catalog_before_generation() {
        let (listener, port) = local_fixture();
        let mut run = Run::local(
            "question",
            "demo",
            port,
            std::env::temp_dir(),
            crate::policy::Actor::Role,
        )
        .unwrap();
        let (mut client, body) = read_request(listener.try_clone().unwrap(), "GET /api/tags");
        assert!(body.is_empty());
        run.stop().unwrap();
        match client.read(&mut [0; 1]) {
            Ok(0) => (),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => (),
            other => panic!("Catalog remained active: {other:?}"),
        }
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn native_ollama_stop_disconnects_pending_response() {
        let (listener, port) = local_fixture();
        let mut run = Run::local(
            "question",
            "test",
            port,
            std::env::temp_dir(),
            crate::policy::Actor::User,
        )
        .unwrap();
        crate::ollama::serve_catalog(&listener, r#"{"models":[{"name":"test:latest"}]}"#);
        let (mut client, _) = read_request(listener, "POST /api/generate");
        assert!(run.poll().unwrap().is_none());
        run.stop().unwrap();
        let mut byte = [0u8; 1];
        match client.read(&mut byte) {
            Ok(0) => (),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => (),
            other => panic!("Connection remained active: {other:?}"),
        }
        assert!(run.poll().unwrap().is_none());
    }
    use super::*;

    #[cfg(unix)]
    #[test]
    fn extra_cli_processes_receive_stdin_and_preserve_unknown_usage() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("fixture");
        for (engine, arguments, response, counts) in [
            (
                Provider::Gemini,
                "--approval-mode plan",
                r#"{"response":"ok","stats":{"models":{"m":{"tokens":{"input":2,"candidates":3}}}}}"#,
                Some((2, 3)),
            ),
            (
                Provider::OpenCode,
                "--agent plan",
                "{\"type\":\"text\",\"part\":{\"text\":\"ok\"}}\n{\"type\":\"step_finish\",\"part\":{\"tokens\":{\"input\":3,\"output\":5}}}",
                Some((3, 5)),
            ),
            (
                Provider::Antigravity,
                "--mode plan --sandbox --disable-slash-commands",
                r#"{"event":"result","result":{"status":"SUCCESS","response":"ok","usage":{"input_tokens":4,"output_tokens":3,"thinking_tokens":1,"cache_read_tokens":2,"total_tokens":7}}}"#,
                Some((4, 3)),
            ),
            (Provider::Aider, "--message-file /dev/stdin", "ok", None),
        ] {
            let model = match engine {
                Provider::OpenCode => "example/model-one",
                Provider::Antigravity => "example-model",
                Provider::Aider => "ollama/test:latest",
                _ => "",
            };
            let script = format!(
                r#"#!/bin/sh
case "$*" in *secret-prompt*) exit 1 ;; *"{arguments}"*) ;; *) exit 2 ;; esac
if [ -n "{model}" ]; then
    case " $* " in *" --model {model} "*) ;; *) exit 4 ;; esac
else
    case " $* " in *" --model "*) exit 5 ;; esac
fi
case "$(cat)" in *secret-prompt*) ;; *) exit 3 ;; esac
printf '%s' '{response}'
"#
            );
            fs::write(&binary, script).unwrap();
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
            let mut run = Run::launch(engine, "secret-prompt", binary.clone(), model).unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            let answer = loop {
                if let Some(answer) = run.poll().unwrap() {
                    break answer;
                }
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(answer.text, "ok");
            assert_eq!(
                answer.usage.input_tokens.zip(answer.usage.output_tokens),
                counts
            );
            assert_eq!(answer.usage.cost_usd, None);
            assert!(run.poll().unwrap().is_none());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blank_responses_do_not_count_as_successful_agent_events() {
        for (provider, raw) in [
            (Provider::Claude, br#"{"result":" "}"#.as_slice()),
            (Provider::Gemini, br#"{"response":""}"#.as_slice()),
        ] {
            assert!(decode(provider, raw).unwrap().0.is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn mock_process_receives_stdin_and_reports_usage() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("provider.sh");
        fs::write(&binary, "#!/bin/sh\nIFS= read -r prompt\n[ \"$prompt\" = \"hello\" ] || exit 2\nprintf '{\"result\":\"answer\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2}}'\n").unwrap();
        let mut mode = fs::metadata(&binary).unwrap().permissions();
        mode.set_mode(0o700);
        fs::set_permissions(&binary, mode).unwrap();
        let mut run = Run::start_binary(Provider::Claude, "hello\n", binary).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        let result = loop {
            if let Some(result) = run.poll().unwrap() {
                break result;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(result.text, "answer");
        assert_eq!(result.usage.input_tokens, Some(3));
        assert_eq!(result.usage.output_tokens, Some(2));
        assert_eq!(result.usage.cost_usd, None);
        assert!(run.poll().unwrap().is_none());
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn supported_cli_models_are_forwarded_as_arguments() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("model.sh");
        fs::write(&binary,"#!/bin/sh\ncase \" $* \" in *\" --model test-model \"*) ;; *) exit 7 ;; esac\ncat >/dev/null\nprintf '{\"result\":\"ok\",\"response\":\"ok\"}'\n").unwrap();
        let mut permissions = fs::metadata(&binary).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&binary, permissions).unwrap();
        for provider in [Provider::Claude, Provider::Gemini] {
            let mut run = Run::launch(provider, "hello", binary.clone(), "test-model").unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(result) = run.poll().unwrap() {
                    assert_eq!(result.text, "ok");
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(Run::launch(Provider::Claude, "hello", binary.clone(), "bad model").is_err());
        assert!(
            Run::launch(
                Provider::Claude,
                "hello",
                binary.clone(),
                "--permission-mode"
            )
            .is_err()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_only_the_owned_process() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("provider.sh");
        fs::write(&binary, "#!/bin/sh\nsleep 20\n").unwrap();
        let mut mode = fs::metadata(&binary).unwrap().permissions();
        mode.set_mode(0o700);
        fs::set_permissions(&binary, mode).unwrap();
        let mut run = Run::start_binary(Provider::Gemini, "hello", binary).unwrap();
        run.stop().unwrap();
        let Worker::Cli(child, _) = &mut run.worker else {
            panic!()
        };
        assert!(child.try_wait().unwrap().is_some());
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn completed_response_wins_over_elapsed_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("provider.sh");
        fs::write(&binary, "#!/bin/sh\nprintf '{\"result\":\"late\"}'\n").unwrap();
        let mut mode = fs::metadata(&binary).unwrap().permissions();
        mode.set_mode(0o700);
        fs::set_permissions(&binary, mode).unwrap();
        let mut run = Run::start_binary(Provider::Claude, "prompt", binary).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(result) = run.output.try_recv() {
                run.ready_output = Some(result);
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        loop {
            let Worker::Cli(child, _) = &mut run.worker else {
                panic!()
            };
            if probe_exit(child).unwrap().is_some() {
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        run.started = Instant::now() - TIMEOUT - Duration::from_secs(1);
        assert_eq!(run.poll().unwrap().unwrap().text, "late");
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn exited_leader_with_inherited_pipe_completes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir().unwrap();
        let binary = dir.join("provider.sh");
        fs::write(
            &binary,
            "#!/bin/sh\nsleep 20 &\nprintf '{\"result\":\"answer\"}'\n",
        )
        .unwrap();
        let mut mode = fs::metadata(&binary).unwrap().permissions();
        mode.set_mode(0o700);
        fs::set_permissions(&binary, mode).unwrap();
        let mut run = Run::start_binary(Provider::Claude, "prompt", binary).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        let result = loop {
            if let Some(result) = run.poll().unwrap() {
                break result;
            }
            assert!(Instant::now() < until, "reader waited for inherited pipe");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(result.text, "answer");
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn charged_error_retains_cached_tokens_and_cost() {
        let db = crate::usage::Ledger::open(Path::new(":memory:")).unwrap();
        let (answer,usage)=decode(Provider::Claude,br#"{"is_error":true,"total_cost_usd":0.5,"usage":{"input_tokens":2,"cache_read_input_tokens":11,"cache_creation_input_tokens":5,"output_tokens":4}}"#).unwrap();
        assert!(answer.is_err());
        let run = db.start_run(2, source(Provider::Claude)).unwrap();
        assert!(db.finish_codex(2, run, "completed", false, None).is_err());
        record(&db, 2, Provider::Claude, &usage, Some(run), "failed").unwrap();
        let events = db.timeline(2, Some(source(Provider::Claude)), 10).unwrap();
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .any(|e| e.id == format!("run:{run}") && e.summary == "failed")
        );
        assert!(
            events
                .iter()
                .any(|e| e.summary.starts_with(&format!("run:{run} · 22 tokens")))
        );
        assert!(
            db.timeline(2, Some(crate::usage::Source::Codex), 10)
                .unwrap()
                .is_empty()
        );
        let totals = db.totals(None, None, false).unwrap();
        assert_eq!((totals.micros, totals.tokens), (500000, 22));
    }

    #[test]
    fn parses_only_reported_usage() {
        let claude = parse(Provider::Claude, br#"{"result":"Done","usage":{"input_tokens":12,"output_tokens":4},"total_cost_usd":0.003}"#).unwrap();
        assert_eq!(claude.text, "Done");
        assert_eq!(
            claude.usage,
            Usage {
                input_tokens: Some(12),
                output_tokens: Some(4),
                cost_partial: false,
                cost_usd: Some(0.003)
            }
        );
        let gemini = parse(Provider::Gemini, br#"{"response":"OK","stats":{"models":{"x":{"tokens":{"input":10,"candidates":3}},"y":{"tokens":{"input":5,"candidates":2}}}}}"#).unwrap();
        assert_eq!(
            gemini.usage,
            Usage {
                input_tokens: Some(15),
                output_tokens: Some(5),
                cost_partial: false,
                cost_usd: None
            }
        );
        assert_eq!(
            parse(Provider::Gemini, br#"{"response":"OK"}"#)
                .unwrap()
                .usage,
            Usage::default()
        );
        assert!(parse(Provider::Claude, b"bad").is_err());
    }
}
