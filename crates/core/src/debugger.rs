//! Local DAP launch client. No attach, terminal requests or automatic target discovery.
use crate::lsp::{read_frame, write_frame};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
struct Identity {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    inode: (u64, u64),
}
fn identity(path: &Path) -> io::Result<Identity> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("Expected a regular debugger input"));
    }
    Ok(Identity {
        len: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        inode: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    })
}

#[derive(Clone, PartialEq)]
struct SourceText(std::sync::Arc<[u8]>);
impl std::fmt::Debug for SourceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reviewed source")
    }
}
fn source_text(path: &Path) -> io::Result<Option<SourceText>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > LIMIT {
        return Ok(None);
    }
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= LIMIT).then(|| SourceText(bytes.into())))
}
fn top_line(root: &Path, source: &Path, body: &Value) -> Option<u32> {
    let frame = &body["stackFrames"][0];
    let path = root.join(frame["source"]["path"].as_str()?);
    if !path.starts_with(root) || path.canonicalize().ok()? != source {
        return None;
    }
    u32::try_from(frame["line"].as_u64()?)
        .ok()
        .filter(|n| *n > 0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    root: PathBuf,
    adapter: PathBuf,
    program: PathBuf,
    source: PathBuf,
    line: u32,
    inputs: [Identity; 3],
    text: Option<SourceText>,
}
impl Launch {
    pub fn review(
        root: &Path,
        adapter: &Path,
        program: &Path,
        source: &Path,
        line: u32,
    ) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !adapter.is_absolute() || line == 0 || !root.is_dir() {
            return Err(io::Error::other(
                "Use an absolute LLDB adapter path and a positive line number",
            ));
        }
        let adapter = adapter.canonicalize()?;
        let program = root.join(program).canonicalize()?;
        let source = root.join(source).canonicalize()?;
        if !adapter.is_file()
            || adapter.starts_with(&root)
            || [&program, &source]
                .iter()
                .any(|p| !p.is_file() || !p.starts_with(&root))
        {
            return Err(io::Error::other(
                "Adapter must be outside the project. Target and source must be files inside it.",
            ));
        }
        Ok(Self {
            inputs: [identity(&adapter)?, identity(&program)?, identity(&source)?],
            text: source_text(&source)?,
            root,
            adapter,
            program,
            source,
            line,
        })
    }
    fn validate(&self) -> io::Result<()> {
        crate::policy::check(&self.root, crate::policy::Action::Debugger)?;
        if Self::review(
            &self.root,
            &self.adapter,
            &self.program,
            &self.source,
            self.line,
        )? != *self
        {
            return Err(io::Error::other("Files changed. Review again."));
        }
        Ok(())
    }
    pub fn description(&self) -> String {
        format!(
            "{} → {}\nBreakpoint {}:{}",
            self.adapter.display(),
            self.program.display(),
            self.source.display(),
            self.line
        )
    }
}

pub struct Debugger {
    launch: Launch,
    child: Child,
    tx: SyncSender<Value>,
    rx: Receiver<io::Result<Value>>,
    protocol: Protocol,
    start: Instant,
    pub lines: Vec<String>,
    pub revision: u64,
    pub state: String,
}
#[derive(Default)]
struct Protocol {
    seq: u64,
    thread: Option<i64>,
    running: Option<i64>,
    quiet_since: Option<Instant>,
    requests: BTreeMap<u64, (String, Instant)>,
    configured: bool,
    stops: u64,
    stack_request: Option<u64>,
    source_line: Option<u32>,
    last_reason: String,
    control: Option<u64>,
    ready: bool,
    ended: bool,
    disconnect_at: Option<Instant>,
    exited_at: Option<Instant>,
}
impl Protocol {
    fn request(&mut self, cmd: &str, args: Value) -> Value {
        self.seq += 1;
        if cmd == "stackTrace" {
            self.stack_request = Some(self.seq);
        }
        if self.requests.len() >= 64 {
            // An adapter may omit old responses after reporting a state transition.
            self.requests.retain(|id, _| {
                Some(*id) == self.control
                    || Some(*id) == self.stack_request
                    || *id > self.seq.saturating_sub(32)
            });
        }
        self.requests.insert(self.seq, (cmd.into(), Instant::now()));
        json!({"seq":self.seq,"type":"request","command":cmd,"arguments":args})
    }
    fn quiet(&self, now: Instant) -> bool {
        self.running.is_some()
            && self.ready
            && !self.ended
            && self.disconnect_at.is_none()
            && self.exited_at.is_none()
            && self.control.is_none()
            && self.quiet_since.is_some_and(|since| {
                now.saturating_duration_since(since) >= Duration::from_secs(15)
            })
    }
    fn delayed(&self, now: Instant) -> Option<&str> {
        if self.ended || self.disconnect_at.is_some() || self.exited_at.is_some() {
            return None;
        }
        self.requests.iter().find_map(|(id, (name, sent))| {
            let current =
                !self.ready || self.control == Some(*id) || self.stack_request == Some(*id);
            (current && now.saturating_duration_since(*sent) >= Duration::from_secs(5))
                .then_some(name.as_str())
        })
    }
    fn response(&mut self, msg: &Value) -> bool {
        let Some(id) = msg["request_seq"].as_u64() else {
            return false;
        };
        let Some((expected, _)) = self.requests.get(&id) else {
            return false;
        };
        if Some(expected.as_str()) != msg["command"].as_str() {
            return false;
        }
        self.requests.remove(&id);
        msg["command"] != "stackTrace" || self.stack_request.take() == Some(id)
    }
    fn event(
        &mut self,
        event: &str,
        body: &Value,
        lines: &mut Vec<String>,
        state: &mut String,
    ) -> Option<Value> {
        if matches!(event, "stopped" | "continued" | "exited" | "terminated") {
            if let Some(id) = self.stack_request.take() {
                self.requests.remove(&id);
            }
            // Events can precede a command response. Keep correlation without changing a newer stop.
            self.control = None;
            self.source_line = None;
            self.quiet_since = None;
        }
        match event {
            "stopped" => {
                self.stops += 1;
                self.last_reason = body["reason"]
                    .as_str()
                    .unwrap_or("unknown")
                    .chars()
                    .take(128)
                    .collect();
                lines.push(format!("Stopped · {}", self.last_reason.escape_debug()));
                self.running = None;
                self.thread = body["threadId"].as_i64();
                *state = "Stopped".into();
                self.thread
                    .map(|id| self.request("stackTrace", json!({"threadId":id,"levels":24})))
            }
            "continued" => {
                self.running = body["threadId"].as_i64().or(self.thread).or(self.running);
                self.thread = None;
                self.quiet_since = Some(Instant::now());
                *state = "Running".into();
                None
            }
            "output" => {
                if let Some(text) = body["output"].as_str() {
                    if self.running.is_some() && !text.is_empty() {
                        self.quiet_since = Some(Instant::now());
                    }
                    lines.push(text.chars().take(2048).collect())
                }
                None
            }
            "exited" => {
                if let Some(code) = body["exitCode"].as_i64() {
                    lines.push(format!("Exit code · {code}"));
                }
                self.running = None;
                self.thread = None;
                self.exited_at = Some(Instant::now());
                *state = "Exited".into();
                None
            }
            "terminated" => {
                self.ended = true;
                *state = "Exited".into();
                None
            }
            _ => None,
        }
    }
    fn control(&mut self, cmd: &str) -> io::Result<Value> {
        if !matches!(cmd, "continue" | "next" | "stepIn" | "stepOut" | "pause") {
            return Err(io::Error::other("Unknown debugger action"));
        }
        if self.ended
            || self.exited_at.is_some()
            || self.disconnect_at.is_some()
            || self.control.is_some()
        {
            return Err(io::Error::other("Wait for the current debugger operation"));
        }
        let id = if cmd == "pause" {
            self.running
        } else {
            self.thread
        }
        .ok_or_else(|| io::Error::other("No eligible thread for this operation"))?;
        let request = self.request(cmd, json!({"threadId":id}));
        self.control = Some(self.seq);
        Ok(request)
    }
}
impl Debugger {
    pub fn start(launch: &Launch) -> io::Result<Self> {
        launch.validate()?;
        let mut child = Command::new(&launch.adapter)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, requests) = mpsc::sync_channel::<Value>(16);
        let (events, rx) = mpsc::sync_channel(64);
        std::thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                if write_frame(&mut stdin, &request).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            loop {
                let result = read_frame(&mut stdout);
                let failed = result.is_err();
                if events.send(result).is_err() || failed {
                    break;
                }
            }
        });
        let mut instance = Self {
            launch: launch.clone(),
            child,
            tx,
            rx,
            protocol: Protocol::default(),
            start: Instant::now(),
            lines: Vec::new(),
            revision: 0,
            state: "Initializing".into(),
        };
        let init=instance.protocol.request("initialize",json!({"adapterID":"lldb","clientID":"kitweft","linesStartAt1":true,"columnsStartAt1":true,"pathFormat":"path","supportsRunInTerminalRequest":false}));
        instance.send(init)?;
        Ok(instance)
    }
    fn send(&self, request: Value) -> io::Result<()> {
        self.tx
            .try_send(request)
            .map_err(|_| io::Error::other("Adapter unavailable or queue full"))
    }
    /// An idle target has no outstanding control or stack request and never times out here.
    pub fn quiet_running(&self) -> bool {
        self.protocol.quiet(Instant::now())
    }
    pub fn delayed_request(&self) -> Option<&str> {
        self.protocol.delayed(Instant::now())
    }
    pub fn stopped_location(&self) -> io::Result<crate::ide_bridge::Snapshot> {
        let line = self
            .protocol
            .source_line
            .filter(|_| {
                self.protocol.thread.is_some()
                    && self.protocol.control.is_none()
                    && self.protocol.disconnect_at.is_none()
                    && !self.protocol.ended
            })
            .ok_or_else(|| io::Error::other("No current frame in the reviewed source"))?;
        let launch = &self.launch;
        crate::document::checked_path(&launch.root, &launch.source)?;
        if identity(&launch.source)? != launch.inputs[2]
            || launch.text.is_none()
            || source_text(&launch.source)? != launch.text
        {
            return Err(io::Error::other("Source changed since launch"));
        }
        let relative = launch
            .source
            .strip_prefix(&launch.root)
            .map_err(io::Error::other)?
            .to_owned();
        Ok(crate::ide_bridge::Snapshot {
            relative,
            line,
            column: 1,
            end_line: line,
            end_column: 1,
            diagnostics: vec![],
        })
    }
    pub fn control(&mut self, cmd: &str) -> io::Result<()> {
        let v = self.protocol.control(cmd)?;
        if let Err(error) = self.send(v) {
            self.protocol.requests.remove(&self.protocol.seq);
            self.protocol.control = None;
            return Err(error);
        }
        Ok(())
    }
    pub fn stop(&mut self) -> io::Result<()> {
        if self.protocol.ended || self.protocol.disconnect_at.is_some() {
            return Ok(());
        }
        let v = self
            .protocol
            .request("disconnect", json!({"terminateDebuggee":true}));
        self.send(v)?;
        self.state = "Disconnecting".into();
        self.protocol.disconnect_at = Some(Instant::now());
        Ok(())
    }
    pub fn poll(&mut self, launch: &Launch) -> io::Result<bool> {
        if self.protocol.ended {
            return Ok(false);
        }
        if &self.launch != launch {
            return Err(io::Error::other("Debugger target changed"));
        }

        if ((!self.protocol.ready && self.start.elapsed() > Duration::from_secs(30))
            || self
                .protocol
                .disconnect_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(3))
            || self
                .protocol
                .exited_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(3)))
            && !self.protocol.ended
        {
            let phase = if self.protocol.disconnect_at.is_some() {
                "disconnect"
            } else if self.protocol.exited_at.is_some() {
                "termination"
            } else {
                self.delayed_request().unwrap_or("startup")
            };
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("Adapter timed out during {phase} · verify target termination"),
            ));
        }
        let previous = (
            self.state.clone(),
            self.protocol.control,
            self.protocol.source_line,
        );
        let mut changed = false;
        for _ in 0..64 {
            let msg = match self.rx.try_recv() {
                Ok(Ok(v)) => v,
                Err(mpsc::TryRecvError::Empty) => break,
                _ => {
                    return Err(io::Error::other(
                        "Adapter disconnected · check target state",
                    ));
                }
            };
            let body = &msg["body"];
            let cmd = msg["command"].as_str().unwrap_or_default();
            if msg["type"] == "response" {
                if !self.protocol.response(&msg) {
                    continue;
                }
                if self.protocol.control.is_some()
                    && self.protocol.control == msg["request_seq"].as_u64()
                {
                    self.protocol.control = None;
                    if msg["success"] == true && cmd != "pause" {
                        self.protocol.event(
                            "continued",
                            &json!({}),
                            &mut self.lines,
                            &mut self.state,
                        );
                    }
                }
            }
            if self.protocol.disconnect_at.is_some()
                && cmd != "disconnect"
                && msg["type"] != "event"
            {
                continue;
            }
            let next = match msg["type"].as_str() {
                Some("request") => {
                    self.protocol.seq += 1;
                    Some(
                        json!({"seq":self.protocol.seq,"type":"response","request_seq":msg["seq"],"command":cmd,"success":false,"message":"Reverse requests are disabled"}),
                    )
                }
                Some("response") if msg["success"] != true => {
                    if matches!(cmd, "initialize" | "launch" | "configurationDone") {
                        return Err(io::Error::other(format!("Adapter rejected {cmd}")));
                    }
                    self.lines.push(format!(
                        "Adapter rejected {cmd}: {}",
                        msg["message"].as_str().unwrap_or("unknown reason")
                    ));
                    None
                }
                Some("response") => match cmd {
                    "initialize" => {
                        launch.validate()?;
                        Some(self.protocol.request("launch",json!({"program":launch.program,"cwd":launch.root,"stopOnEntry":true,"runInTerminal":false})))
                    }
                    "setBreakpoints" => {
                        self.lines.push(format!(
                            "Breakpoint verified: {}",
                            body["breakpoints"][0]["verified"] == true
                        ));
                        Some(self.protocol.request("configurationDone", json!({})))
                    }
                    "configurationDone" => {
                        self.protocol.ready = true;
                        None
                    }
                    "stackTrace" => {
                        self.protocol.source_line = top_line(&launch.root, &launch.source, body);
                        for frame in body["stackFrames"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(24)
                        {
                            self.lines.push(format!(
                                "{}   {}:{}",
                                frame["name"].as_str().unwrap_or("?"),
                                frame["source"]["path"].as_str().unwrap_or("?"),
                                frame["line"]
                            ));
                        }
                        None
                    }
                    "disconnect" => {
                        self.protocol.ended = true;
                        self.state = "Disconnected".into();
                        None
                    }
                    _ => None,
                },
                Some("event") => match msg["event"].as_str() {
                    Some("initialized")
                        if !self.protocol.configured && self.protocol.disconnect_at.is_none() =>
                    {
                        self.protocol.configured = true;
                        Some(self.protocol.request("setBreakpoints",json!({"source":{"path":launch.source},"breakpoints":[{"line":launch.line}]})))
                    }
                    Some(event) => {
                        self.protocol
                            .event(event, body, &mut self.lines, &mut self.state)
                    }
                    _ => None,
                },
                _ => None,
            };
            changed |= matches!(msg["event"].as_str(), Some("output" | "stopped" | "exited"))
                || msg["command"] == "stackTrace"
                || msg["command"] == "setBreakpoints"
                || (msg["type"] == "response" && msg["success"] != true);
            if let Some(v) = next {
                self.send(v)?
            }
            if self.protocol.ended {
                break;
            }
        }
        if changed
            || previous
                != (
                    self.state.clone(),
                    self.protocol.control,
                    self.protocol.source_line,
                )
        {
            self.revision = self.revision.wrapping_add(1);
        }
        if self.lines.len() > 500 {
            self.lines.drain(..self.lines.len() - 500);
        }
        Ok(!self.protocol.ended)
    }
}
impl Drop for Debugger {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapter_messages_are_framed_and_controls_require_thread() {
        let mut protocol = Protocol::default();
        assert!(protocol.control("next").is_err());
        protocol.thread = Some(12);
        assert!(protocol.control("evaluate").is_err());
        let request = protocol.control("next").unwrap();
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &request).unwrap();
        let reply = read_frame(&mut bytes.as_slice()).unwrap();
        assert_eq!(reply["arguments"]["threadId"], 12);
        assert_eq!(reply["command"], "next");
    }
    #[test]
    fn navigation_only_follows_the_top_reviewed_frame() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-top-frame-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("main.rs");
        std::fs::write(&source, "first").unwrap();
        let text = source_text(&source).unwrap();
        std::fs::write(&source, "other").unwrap();
        assert_ne!(text, source_text(&source).unwrap());
        let caller = json!({"source":{"path":"main.rs"},"line":3});
        let library = json!({"source":{"path":"lib.rs"},"line":2});
        assert_eq!(
            top_line(&dir, &source, &json!({"stackFrames":[library,caller]})),
            None
        );
        assert_eq!(
            top_line(&dir, &source, &json!({"stackFrames":[caller]})),
            Some(3)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn late_stack_cannot_replace_the_current_stop() {
        let mut p = Protocol::default();
        let mut lines = vec![];
        let mut state = String::new();
        let stop = json!({"threadId":5,"reason":"breakpoint"});
        let first = p.event("stopped", &stop, &mut lines, &mut state).unwrap();
        p.event("continued", &json!({"threadId":5}), &mut lines, &mut state);
        let second = p.event("stopped", &stop, &mut lines, &mut state).unwrap();
        assert!(!p.response(&json!({"command":"stackTrace","request_seq":first["seq"]})));
        assert!(p.response(&json!({"command":"stackTrace","request_seq":second["seq"]})));
        p.source_line = Some(7);
        p.event("continued", &json!({"threadId":5}), &mut lines, &mut state);
        assert!(p.source_line.is_none());
    }
    #[test]
    fn quiet_target_is_not_a_timeout_or_a_reason_to_issue_controls() {
        let mut p = Protocol {
            ready: true,
            thread: Some(42),
            ..Default::default()
        };
        let mut lines = Vec::new();
        let mut state = String::new();
        p.event("continued", &json!({}), &mut lines, &mut state);
        let start = p.quiet_since.unwrap();
        assert!(!p.quiet(start + Duration::from_secs(14)));
        assert!(p.quiet(start + Duration::from_secs(15)));
        assert!(p.requests.is_empty() && !p.ended);
        p.quiet_since = start.checked_sub(Duration::from_secs(20));
        p.event("output", &json!({"output":"ready"}), &mut lines, &mut state);
        assert!(!p.quiet(Instant::now()));
        p.control("pause").unwrap();
        assert!(!p.quiet(start + Duration::from_secs(90)));
        p.event("stopped", &json!({"threadId":42}), &mut lines, &mut state);
        assert!(!p.quiet(start + Duration::from_secs(90)));
    }

    #[test]
    fn stalled_request_reports_only_its_command_and_never_replays() {
        let mut p = Protocol {
            ready: true,
            thread: Some(8),
            ..Default::default()
        };
        let request = p.control("next").unwrap();
        let late = Instant::now() + Duration::from_secs(6);
        assert_eq!(p.delayed(Instant::now()), None);
        assert_eq!(p.delayed(late), Some("next"));
        assert!(p.control("next").is_err());
        let mut lines = Vec::new();
        let mut state = String::new();
        let stack = p
            .event(
                "stopped",
                &json!({"threadId":8,"reason":"breakpoint"}),
                &mut lines,
                &mut state,
            )
            .unwrap();
        let late_reply = json!({"command":"next","request_seq":request["seq"]});
        assert!(p.response(&late_reply));
        assert!(!p.response(&late_reply));
        assert_eq!(p.thread, Some(8));
        assert_eq!(p.control, None);
        assert_eq!(p.delayed(late), Some("stackTrace"));
        assert!(p.response(&json!({"command":"stackTrace","request_seq":stack["seq"]})));
        assert_eq!(p.delayed(late), None);
        p.event("continued", &json!({}), &mut lines, &mut state);
        assert_eq!(p.delayed(late + Duration::from_secs(3600)), None);
        assert!(p.requests.is_empty());
    }
    #[test]
    fn response_requires_matching_id_and_command_once() {
        let mut p = Protocol::default();
        p.request("initialize", json!({}));
        assert!(!p.response(&json!({"command":"initialize","request_seq":2})));
        assert!(!p.response(&json!({"command":"launch","request_seq":1})));
        let message = json!({"command":"initialize","request_seq":1});
        assert!(p.response(&message));
        assert!(!p.response(&message));
    }
    #[test]
    fn pause_targets_the_resumed_thread_and_refuses_stepping_while_running() {
        let mut protocol = Protocol::default();
        let mut lines = vec![];
        let mut state = String::new();
        protocol.event("stopped", &json!({"threadId":8}), &mut lines, &mut state);
        assert!(protocol.control("pause").is_err());
        protocol.event("continued", &json!({"threadId":8}), &mut lines, &mut state);
        assert!(protocol.control("next").is_err());
        assert_eq!(
            protocol.control("pause").unwrap()["arguments"]["threadId"],
            8
        );
        protocol.event("exited", &json!({"exitCode":0}), &mut lines, &mut state);
        assert!(protocol.control("pause").is_err());
    }
    #[test]
    fn replacement_at_same_path_invalidates_review_before_adapter_start() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-dap-review-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let program = dir.join("fixture");
        let source = dir.join("source.rs");
        std::fs::write(&source, "fn main() {}").unwrap();
        std::fs::write(&program, "initial").unwrap();
        let review = || {
            Launch::review(
                &dir,
                &std::env::current_exe().unwrap(),
                &program,
                &source,
                1,
            )
            .unwrap()
        };
        let first = review();
        std::fs::write(&program, "replacement").unwrap();
        let second = review();
        std::fs::write(&source, "fn changed() {}").unwrap();
        let third = review();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_ne!(first, second);
        assert_ne!(second, third);
    }

    #[test]
    #[ignore = "requires an installed LLDB DAP adapter and rustc; launches only the generated local fixture"]
    fn installed_adapter_controls_a_local_rust_fixture() {
        let adapter = std::env::var_os("KITWEFT_TEST_LLDB_DAP")
            .map(PathBuf::from)
            .expect("Set KITWEFT_TEST_LLDB_DAP");
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-dap-real-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("main.rs");
        let program = root.join(format!("fixture{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&source,"fn main() {\n    let x = 41;\n    println!(\"KITWEFT_DAP_{}\", x + 1);\n    std::thread::sleep(std::time::Duration::from_millis(2000));\n}\n").unwrap();
        assert!(
            Command::new("rustc")
                .arg("-g")
                .arg(&source)
                .arg("-o")
                .arg(&program)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        let launch = Launch::review(&root, &adapter, &program, &source, 3).unwrap();
        let mut debugger = Debugger::start(&launch).unwrap();
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut resumed = 0;
        let mut hit = false;
        let mut requested = false;
        let mut paused = false;
        while debugger.poll(&launch).unwrap() {
            if Instant::now() >= deadline || debugger.protocol.stops > 12 {
                let diagnostic = format!(
                    "state={} · stops={} · reason={} · waiting={:?} · ready={}",
                    debugger.state,
                    debugger.protocol.stops,
                    debugger.protocol.last_reason,
                    debugger.delayed_request(),
                    debugger.protocol.ready
                );
                let _ = debugger.stop();
                panic!("unexpected debugger {diagnostic}");
            }
            if debugger.state == "Stopped"
                && debugger.protocol.stops > resumed
                && !debugger
                    .protocol
                    .requests
                    .values()
                    .any(|(cmd, _)| cmd == "stackTrace")
            {
                hit |= debugger.protocol.last_reason == "breakpoint"
                    && debugger.lines.iter().any(|l| l.contains("main.rs:3"));
                paused |= requested;
                if hit && !requested {
                    let location = debugger.stopped_location().unwrap();
                    assert_eq!(location.relative, Path::new("main.rs"));
                    assert_eq!(location.line, 3);
                }
                resumed = debugger.protocol.stops;
                debugger.control("continue").unwrap();
            } else if hit
                && !requested
                && debugger.state == "Running"
                && debugger.lines.iter().any(|l| l.contains("KITWEFT_DAP_42"))
            {
                assert!(debugger.stopped_location().is_err());
                debugger.control("pause").unwrap();
                requested = true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            hit && requested
                && paused
                && debugger
                    .lines
                    .iter()
                    .any(|l| l == "Breakpoint verified: true"),
            "hit={hit} requested={requested} paused={paused}, stops={:?}",
            debugger
                .lines
                .iter()
                .filter(|l| l.starts_with("Stopped")
                    || l.starts_with("Adapter rejected")
                    || l.contains("KITWEFT_DAP"))
                .collect::<Vec<_>>()
        );
        assert!(debugger.lines.iter().any(|l| l == "Exit code · 0"));
        assert_eq!(debugger.state, "Exited");
        drop(debugger);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_relative_adapter_or_external_target() {
        let root = std::env::current_dir().unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(Launch::review(&root, Path::new("lldb-dap"), &exe, &exe, 1).is_err());
        assert!(Launch::review(&root, &exe, &exe, Path::new("../Cargo.toml"), 0).is_err());
    }
    #[test]
    fn late_output_after_exit_is_kept_until_terminated() {
        let mut protocol = Protocol::default();
        let mut lines = vec!["old".to_string(); 500];
        let mut state = String::new();
        protocol.event("exited", &json!({"exitCode":0}), &mut lines, &mut state);
        assert!(!protocol.ended);
        protocol.event(
            "output",
            &json!({"output":"last line"}),
            &mut lines,
            &mut state,
        );
        assert_eq!(lines.last().unwrap(), "last line");
        protocol.event("terminated", &json!({}), &mut lines, &mut state);
        assert!(protocol.ended);
    }
    #[test]
    fn continued_does_not_clear_disconnect_deadline() {
        let mut protocol = Protocol {
            thread: Some(7),
            disconnect_at: Some(Instant::now()),
            ..Protocol::default()
        };
        let mut lines = Vec::new();
        let mut state = "Disconnecting".to_string();
        protocol.event("continued", &json!({}), &mut lines, &mut state);
        assert_eq!(protocol.thread, None);
        assert!(protocol.disconnect_at.is_some());
    }
}
