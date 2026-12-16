//! Local metadata triggers for explicitly armed, reviewed workflow templates.
use crate::workflow::{self, Plan, Runner, State};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const MAX_RULES: usize = 8;
const MAX_RUNS: usize = 2;
const MAX_PER_ARM: u8 = 10;

#[derive(Clone, Debug)]
pub enum Kind {
    Interval(Duration),
    File(PathBuf),
    GitHead,
    Event(Event),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    ServiceExited,
    AgentSucceeded,
}
#[derive(Clone, Debug)]
pub struct Rule {
    pub id: String,
    pub template: String,
    pub kind: Kind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: SystemTime,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Baseline {
    File(Option<Stamp>),
    Git(Option<Stamp>, Option<Stamp>),
    Interval,
}

pub struct Watch {
    pub rule: Rule,
    pub active: bool,
    pub pending: bool,
    pub runs: u64,
    since_arm: u8,
    pub status: String,
    pub last: Vec<String>,
    expected: String,
    plan: Plan,
    baseline: Baseline,
    next: Instant,
    target: Option<PathBuf>,
    runner: Option<Runner>,
    history: VecDeque<String>,
}
impl Watch {
    pub fn history(&self) -> &VecDeque<String> {
        &self.history
    }
}

pub struct Triggers {
    root: PathBuf,
    templates: PathBuf,
    pub rules: Vec<Watch>,
}
impl Triggers {
    pub fn new(root: &Path, templates: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Workspace is not a directory",
            ));
        }
        Ok(Self {
            root,
            templates: templates.to_owned(),
            rules: Vec::new(),
        })
    }
    pub fn busy(&self) -> bool {
        self.rules
            .iter()
            .any(|w| w.active || w.runner.as_ref().is_some_and(Runner::busy))
    }
    pub fn add(&mut self, rule: Rule) -> Result<(), String> {
        if self.rules.len() >= MAX_RULES {
            return Err("At most eight triggers are supported".into());
        }
        if rule.id.is_empty()
            || rule.id.len() > 64
            || !rule
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || self.rules.iter().any(|w| w.rule.id == rule.id)
        {
            return Err("Use a unique trigger ID with letters, digits, _ or -".into());
        }
        if let Kind::Interval(duration) = rule.kind
            && !(Duration::from_secs(5)..=Duration::from_secs(86_400)).contains(&duration)
        {
            return Err("Interval must be between 5 seconds and 24 hours".into());
        }
        self.rules.push(Watch {
            rule,
            active: false,
            pending: false,
            runs: 0,
            since_arm: 0,
            status: "Ready to arm".into(),
            last: Vec::new(),
            expected: String::new(),
            plan: Plan { tasks: Vec::new() },
            baseline: Baseline::Interval,
            next: Instant::now(),
            target: None,
            runner: None,
            history: VecDeque::new(),
        });
        Ok(())
    }
    pub fn arm(&mut self, id: &str) -> Result<(), String> {
        let watch = self
            .rules
            .iter_mut()
            .find(|w| w.rule.id == id)
            .ok_or("Trigger not found")?;
        if watch.active {
            return Err("Trigger is already armed".into());
        }
        if watch.runner.is_some() {
            return Err("Wait for the previous run to finish".into());
        }
        crate::policy::check(&self.root, crate::policy::Action::Workflow)
            .map_err(|e| e.to_string())?;
        crate::policy::check(&self.root, crate::policy::Action::Shell)
            .map_err(|e| e.to_string())?;
        let exact = workflow::load_template(&self.templates, &watch.rule.template)
            .map_err(|e| format!("Template unavailable: {e}"))?;
        let plan = Plan::parse(&exact)?;
        if let Some(step) = plan.tasks.iter().find(|t| t.manual || t.breakpoint) {
            return Err(format!(
                "{} needs user input. Open this template in Workflows instead.",
                step.id
            ));
        }
        let (baseline, target) = baseline(&self.root, &watch.rule.kind)?;
        watch.expected = exact;
        watch.plan = plan;
        watch.baseline = baseline;
        watch.target = target;
        watch.next = Instant::now()
            + match watch.rule.kind {
                Kind::Interval(interval) => interval,
                _ => Duration::ZERO,
            };
        watch.active = true;
        watch.since_arm = 0;
        watch.pending = false;
        watch.status = "Armed · waiting for next event".into();
        Ok(())
    }
    pub fn pause(&mut self, id: &str) -> Result<(), String> {
        let watch = self
            .rules
            .iter_mut()
            .find(|w| w.rule.id == id)
            .ok_or("Trigger not found")?;
        watch.active = false;
        watch.pending = false;
        watch.status = if watch.runner.as_ref().is_some_and(Runner::busy) {
            "Paused · current run is finishing"
        } else {
            "Paused"
        }
        .into();
        Ok(())
    }
    pub fn signal(&mut self, event: Event) {
        for watch in &mut self.rules {
            if watch.active && matches!(watch.rule.kind, Kind::Event(kind) if kind == event) {
                watch.pending = true;
            }
        }
    }
    pub fn tick(&mut self) {
        self.tick_at(Instant::now())
    }
    fn tick_at(&mut self, now: Instant) {
        for watch in &mut self.rules {
            if let Some(run) = &mut watch.runner {
                run.tick();
                if !run.busy() {
                    watch.runs += 1;
                    watch.since_arm += 1;
                    let failed = run
                        .steps
                        .iter()
                        .any(|step| !matches!(step.state, State::Passed | State::Skipped));
                    watch.last = run
                        .steps
                        .iter()
                        .flat_map(|step| {
                            std::iter::once(format!(
                                "{} · {:?} · exit {:?}",
                                step.task.id, step.state, step.exit_code
                            ))
                            .chain(step.log.lines().iter().cloned())
                        })
                        .take(1_000)
                        .collect();
                    watch.history.push_back(format!(
                        "Run {} · {} · {}",
                        watch.runs,
                        run.activity_label(),
                        if failed { "failed" } else { "passed" }
                    ));
                    if watch.history.len() > 20 {
                        watch.history.pop_front();
                    }
                    watch.runner = None;
                    if watch.active && matches!(watch.rule.kind, Kind::File(_) | Kind::GitHead) {
                        // A change made by the workflow is indistinguishable from an external edit.
                        let current = snapshot(&watch.rule.kind, watch.target.as_deref());
                        if watch.pending || current.as_ref() != Ok(&watch.baseline) {
                            watch.active = false;
                            watch.pending = false;
                            watch.status="Paused · watched input changed during execution. Review before rearming.".into();
                            continue;
                        }
                    }
                    if watch.since_arm >= MAX_PER_ARM {
                        watch.active = false;
                        watch.pending = false;
                        watch.status = "Paused after ten runs · review and arm again".into();
                        continue;
                    }
                    watch.status = if watch.active {
                        "Waiting for the next event"
                    } else {
                        "Paused"
                    }
                    .into();
                }
            }
        }
        for watch in &mut self.rules {
            if !watch.active {
                continue;
            }
            match workflow::load_template(&self.templates, &watch.rule.template) {
                Ok(current) if current == watch.expected => {}
                _ => {
                    watch.active = false;
                    watch.pending = false;
                    watch.status = "Template changed or disappeared · review and arm again".into();
                    continue;
                }
            }
            match &watch.rule.kind {
                Kind::Interval(interval) if now >= watch.next => {
                    watch.pending = true;
                    watch.next = now + *interval;
                }
                Kind::File(_) | Kind::GitHead => {
                    match snapshot(&watch.rule.kind, watch.target.as_deref()) {
                        Ok(next) if next != watch.baseline => {
                            watch.baseline = next;
                            watch.pending = true
                        }
                        Ok(_) => {}
                        Err(error) => {
                            watch.active = false;
                            watch.pending = false;
                            watch.status = format!("Paused · {error}")
                        }
                    }
                }
                _ => {}
            }
        }
        let mut running = self
            .rules
            .iter()
            .filter(|w| w.runner.as_ref().is_some_and(Runner::busy))
            .count();
        for watch in &mut self.rules {
            if running >= crate::resources::limit(MAX_RUNS) {
                break;
            }
            if !watch.active || !watch.pending || watch.runner.is_some() {
                continue;
            }
            match Runner::new(&self.root, watch.plan.clone()) {
                Ok(mut run) => {
                    run.tick();
                    watch.runner = Some(run);
                    watch.pending = false;
                    watch.status = "Running reviewed template".into();
                    running += 1;
                }
                Err(error) => {
                    watch.active = false;
                    watch.pending = false;
                    watch.status = format!("Paused · cannot start: {error}")
                }
            }
        }
    }
}
fn metadata(path: &Path) -> io::Result<Option<Stamp>> {
    let info = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !info.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Watched path is no longer a regular file",
        ));
    }
    Ok(Some(Stamp {
        length: info.len(),
        modified: info.modified()?,
    }))
}
fn git_dir(root: &Path) -> Result<PathBuf, String> {
    let dot = root.join(".git");
    let info = dot
        .symlink_metadata()
        .map_err(|_| "Git metadata is unavailable")?;
    if info.is_dir() {
        return Ok(dot);
    }
    if !info.is_file() || info.len() > 4_096 {
        return Err("Unsupported Git worktree marker".into());
    }
    let text = fs::read_to_string(&dot).map_err(|_| "Git marker is unreadable")?;
    let marker = text
        .trim()
        .strip_prefix("gitdir: ")
        .ok_or("Invalid Git worktree marker")?;
    let path = dot
        .parent()
        .unwrap()
        .join(marker)
        .canonicalize()
        .map_err(|_| "Git worktree metadata is missing")?;
    if !path.is_dir() {
        return Err("Git worktree metadata is not a directory".into());
    }
    Ok(path)
}
fn baseline(root: &Path, kind: &Kind) -> Result<(Baseline, Option<PathBuf>), String> {
    match kind {
        Kind::Interval(_) | Kind::Event(_) => Ok((Baseline::Interval, None)),
        Kind::File(file) => {
            let target = root
                .join(file)
                .canonicalize()
                .map_err(|_| "Selected file does not exist")?;
            if !target.starts_with(root)
                || !target.is_file()
                || target
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err("Select a regular file inside the workspace".into());
            }
            Ok((
                Baseline::File(metadata(&target).map_err(|e| e.to_string())?),
                Some(target),
            ))
        }
        Kind::GitHead => {
            let target = git_dir(root)?;
            Ok((snapshot(kind, Some(&target))?, Some(target)))
        }
    }
}
fn snapshot(kind: &Kind, target: Option<&Path>) -> Result<Baseline, String> {
    let target = target.ok_or("Trigger target unavailable")?;
    match kind {
        Kind::File(_) => metadata(target)
            .map(Baseline::File)
            .map_err(|e| e.to_string()),
        Kind::GitHead => {
            let head = metadata(&target.join("HEAD")).map_err(|e| e.to_string())?;
            let log = metadata(&target.join("logs/HEAD")).map_err(|e| e.to_string())?;
            Ok(Baseline::Git(head, log))
        }
        Kind::Interval(_) | Kind::Event(_) => Ok(Baseline::Interval),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn fixture() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "kitweft-trigger-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let dir = root.join("settings");
        workflow::save_template(
            &dir,
            "check",
            r#"{"tasks":[{"id":"one","command":"printf ran > marker"}]}"#,
        )
        .unwrap();
        (root, dir)
    }
    #[test]
    fn unattended_rules_refuse_manual_steps_before_launching_any_command() {
        let (root, dir) = fixture();
        let mut manager = Triggers::new(&root, &dir).unwrap();
        for flag in ["manual", "breakpoint"] {
            let json = serde_json::json!({"tasks":[{"id":"one","command":"touch marker"},{"id":"hold","command":"exit 1","needs":["one"],(flag):true}]});
            workflow::save_template(&dir, flag, &json.to_string()).unwrap();
            manager
                .add(Rule {
                    id: flag.into(),
                    template: flag.into(),
                    kind: Kind::Event(Event::ServiceExited),
                })
                .unwrap();
            assert!(manager.arm(flag).unwrap_err().contains("hold"));
        }
        manager.signal(Event::ServiceExited);
        manager.tick();
        assert!(!manager.busy() && !root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn events_are_scoped_coalesced_and_rechecked() {
        let (root, dir) = fixture();
        let mut manager = Triggers::new(&root, &dir).unwrap();
        manager
            .add(Rule {
                id: "event".into(),
                template: "check".into(),
                kind: Kind::Event(Event::AgentSucceeded),
            })
            .unwrap();
        manager.signal(Event::AgentSucceeded);
        assert!(!manager.rules[0].pending);
        manager.arm("event").unwrap();
        assert!(manager.busy());
        manager.pause("event").unwrap();
        assert!(!manager.busy());
        manager.arm("event").unwrap();
        manager.signal(Event::ServiceExited);
        assert!(!manager.rules[0].pending);
        manager.signal(Event::AgentSucceeded);
        manager.signal(Event::AgentSucceeded);
        assert!(manager.rules[0].pending);
        fs::remove_dir_all(dir).unwrap();
        manager.tick();
        assert!(!manager.busy() && !manager.rules[0].pending);
        assert!(!root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn start_is_explicit_and_stale_template_pauses_without_running() {
        let (root, dir) = fixture();
        let mut manager = Triggers::new(&root, &dir).unwrap();
        manager
            .add(Rule {
                id: "interval".into(),
                template: "check".into(),
                kind: Kind::Interval(Duration::from_secs(5)),
            })
            .unwrap();
        manager.tick();
        assert!(!root.join("marker").exists());
        manager.arm("interval").unwrap();
        manager.tick();
        assert!(!root.join("marker").exists());
        fs::write(
            dir.join("check.json"),
            r#"{"tasks":[{"id":"one","command":"printf altered > marker"}]}"#,
        )
        .unwrap();
        manager.tick_at(Instant::now() + Duration::from_secs(6));
        assert!(!manager.rules[0].active && !root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn interval_stops_after_bounded_runs() {
        let (root, dir) = fixture();
        let mut manager = Triggers::new(&root, &dir).unwrap();
        manager
            .add(Rule {
                id: "interval".into(),
                template: "check".into(),
                kind: Kind::Interval(Duration::from_secs(5)),
            })
            .unwrap();
        manager.arm("interval").unwrap();
        let start = Instant::now();
        for n in 1..=10 {
            let later = start + Duration::from_secs(n * 6);
            manager.tick_at(later);
            let deadline = Instant::now() + Duration::from_secs(5);
            while manager.rules[0].runner.is_some() {
                assert!(Instant::now() < deadline);
                manager.tick_at(later);
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        assert_eq!(manager.rules[0].runs, 10);
        assert!(!manager.rules[0].active);
        assert!(manager.rules[0].status.contains("ten runs"));
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn file_and_git_triggers_coalesce_and_pause() {
        let (root, dir) = fixture();
        let file = root.join("input.txt");
        fs::write(&file, "a").unwrap();
        let mut manager = Triggers::new(&root, &dir).unwrap();
        manager
            .add(Rule {
                id: "file".into(),
                template: "check".into(),
                kind: Kind::File(PathBuf::from("input.txt")),
            })
            .unwrap();
        manager.arm("file").unwrap();
        manager.tick();
        assert!(!root.join("marker").exists());
        fs::write(&file, "a longer file").unwrap();
        manager.tick();
        assert!(manager.rules[0].runner.is_some());
        fs::write(&file, "again and longer").unwrap();
        manager.tick();
        let deadline = Instant::now() + Duration::from_secs(5);
        while manager.rules[0].runs < 1 {
            assert!(Instant::now() < deadline);
            manager.tick();
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(fs::read_to_string(root.join("marker")).unwrap(), "ran");
        assert!(!manager.rules[0].active);
        manager.pause("file").unwrap();
        fs::write(&file, "more text").unwrap();
        manager.tick();
        assert!(!manager.busy());
        let status = Command::new("git")
            .args(["init", "-q"])
            .arg(&root)
            .status()
            .unwrap();
        assert!(status.success());
        manager
            .add(Rule {
                id: "git".into(),
                template: "check".into(),
                kind: Kind::GitHead,
            })
            .unwrap();
        manager.arm("git").unwrap();
        manager.tick();
        let status = Command::new("git")
            .current_dir(&root)
            .args(["config", "user.name", "Test"])
            .status()
            .unwrap();
        assert!(status.success());
        let status = Command::new("git")
            .current_dir(&root)
            .args(["config", "user.email", "test@example.invalid"])
            .status()
            .unwrap();
        assert!(status.success());
        let status = Command::new("git")
            .current_dir(&root)
            .args(["commit", "--allow-empty", "-qm", "first"])
            .status()
            .unwrap();
        assert!(status.success());
        manager.tick();
        assert!(manager.rules[1].pending || manager.rules[1].runner.is_some());
        manager.pause("git").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while manager.rules[1].runner.is_some() {
            assert!(Instant::now() < deadline);
            manager.tick();
            std::thread::sleep(Duration::from_millis(10))
        }
        fs::remove_dir_all(root).unwrap();
    }
}
