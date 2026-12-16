//! Explicit local command workflows. Reading a project never starts a workflow.
pub(crate) mod activity;
pub mod demonstration;
pub mod templates;
use crate::{terminal::Terminal, transcript::Transcript};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_TASKS: usize = 64;
const MAX_COMMAND: usize = 2048;
const MAX_RUNNING: usize = 3;
const EXTERNAL_TIMEOUT: Duration = Duration::from_secs(60);

const MAX_EFFECT_FILE: u64 = 64 * 1024;

struct EffectStore {
    file: PathBuf,
}
impl EffectStore {
    fn open(root: &Path) -> io::Result<Self> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| io::Error::other("User settings folder unavailable"))?;
        Self::at(root, &PathBuf::from(home).join(".kitweft"))
    }
    fn at(root: &Path, settings: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let name = root
            .to_str()
            .ok_or_else(|| io::Error::other("Project path must be UTF-8"))?;
        let hash = name.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
        Ok(Self {
            file: settings
                .join("workflow-effects")
                .join(format!("{hash:016x}.json")),
        })
    }
    fn ensure_dir(&self) -> io::Result<()> {
        for dir in [
            self.file.parent().unwrap().parent().unwrap(),
            self.file.parent().unwrap(),
        ] {
            match dir.symlink_metadata() {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => (),
                Ok(_) => {
                    return Err(io::Error::other(
                        "Effect settings folder is not a regular directory",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        fs::DirBuilder::new().mode(0o700).create(dir)?;
                    }
                    #[cfg(not(unix))]
                    {
                        fs::create_dir(dir)?;
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    fn read(&self) -> io::Result<Value> {
        let meta = match self.file.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(json!({"version":1,"tasks":{}}));
            }
            Err(error) => return Err(error),
        };
        if !meta.is_file() || meta.len() > MAX_EFFECT_FILE {
            return Err(io::Error::other("Invalid effect outcome ledger"));
        }
        let data: Value = serde_json::from_slice(&fs::read(&self.file)?)?;
        if data["version"] != 1 || !data["tasks"].is_object() {
            return Err(io::Error::other("Invalid effect outcome ledger"));
        }
        Ok(data)
    }
    fn update(&self, change: impl FnOnce(&mut Value) -> io::Result<()>) -> io::Result<()> {
        self.ensure_dir()?;
        let lock_path = self.file.with_extension("lock");
        if lock_path
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(io::Error::other("Effect ledger lock is a symlink"));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let _guard = crate::settings_lock(options.open(lock_path)?)?;
        let mut data = self.read()?;
        change(&mut data)?;
        let bytes = serde_json::to_vec(&data)?;
        if bytes.len() as u64 > MAX_EFFECT_FILE {
            return Err(io::Error::other(
                "Effect ledger exceeds 64 KiB. List and explicitly reset resolved effect records",
            ));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let temp = self
            .file
            .with_extension(format!("{}-{stamp}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut out = options.open(&temp)?;
        let result = (|| -> io::Result<()> {
            use io::Write;
            out.write_all(&bytes)?;
            out.sync_all()?;
            fs::rename(&temp, &self.file)?;
            #[cfg(unix)]
            fs::File::open(self.file.parent().unwrap())?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
    fn claim(&self, task: &Task, workflow: &str) -> io::Result<()> {
        self.update(|data| {
            let tasks = data["tasks"].as_object_mut().ok_or_else(|| io::Error::other("Invalid effect ledger"))?;
            if tasks.contains_key(&task.id) { return Err(io::Error::new(io::ErrorKind::AlreadyExists, "External task already has an outcome record. Reconcile or explicitly reset it")); }
            tasks.insert(task.id.clone(), json!({"effect":task.effect.as_str(),"fingerprint":fingerprint(task),"workflow":workflow,"state":"unknown"}));
            Ok(())
        })
    }
    fn transition(&self, id: &str, state: &str, expected: Option<&str>) -> io::Result<()> {
        self.update(|data| {
            let record = data["tasks"].get_mut(id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "No pending external outcome")
            })?;
            if record["state"] != "unknown" && record["state"] != "abandoned" {
                return Err(io::Error::other("External outcome was already resolved"));
            }
            if expected.is_some_and(|digest| record["fingerprint"].as_str() != Some(digest)) {
                return Err(io::Error::other(
                    "External command record changed. Review it again",
                ));
            }
            record["state"] = json!(state);
            Ok(())
        })
    }
    fn resolved_state(&self, task: &Task, workflow: &str) -> io::Result<Option<State>> {
        let data = self.read()?;
        let Some(record) = data["tasks"].get(&task.id) else {
            return Ok(None);
        };
        if record["effect"].as_str() != Some(task.effect.as_str())
            || record["fingerprint"].as_str() != Some(fingerprint(task).as_str())
            || record["workflow"].as_str() != Some(workflow)
        {
            return Err(io::Error::other(
                "External outcome belongs to another workflow",
            ));
        }
        Ok(match record["state"].as_str() {
            Some("success") => Some(State::Passed),
            Some("failure") => Some(State::Failed),
            Some("abandoned") => Some(State::Abandoned),
            Some("unknown") => Some(State::NeedsReconciliation),
            _ => return Err(io::Error::other("Invalid external outcome record")),
        })
    }
    fn reset(&self, id: &str) -> io::Result<()> {
        self.update(|data| {
            let tasks = data["tasks"]
                .as_object_mut()
                .ok_or_else(|| io::Error::other("Invalid effect ledger"))?;
            let record = tasks.get(id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "No external outcome record")
            })?;
            if record["state"] != "success" && record["state"] != "failure" {
                return Err(io::Error::other(
                    "Reconcile the unknown outcome before authorizing another execution",
                ));
            }
            tasks.remove(id);
            Ok(())
        })
    }
}
fn fingerprint(task: &Task) -> String {
    let hash = task
        .effect
        .as_str()
        .bytes()
        .chain(task.command.bytes())
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
    format!("{hash:016x}")
}
fn workflow_fingerprint(tasks: &[Task]) -> String {
    // shortcut: Debug changes across releases fail closed; use a stable schema when plans need migration.
    let mut rows = tasks.iter().collect::<Vec<_>>();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let hash = format!("{rows:?}")
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
    format!("{hash:016x}")
}
fn validate_evidence(evidence: &str) -> Result<(), String> {
    if evidence.trim().chars().count() < 8
        || evidence.chars().count() > 512
        || evidence.chars().any(char::is_control)
        || crate::memory::sensitive(evidence)
    {
        return Err("Enter 8 to 512 characters of independent, non-secret outcome evidence".into());
    }
    Ok(())
}
pub fn reconcile_pending(
    root: &Path,
    id: &str,
    succeeded: bool,
    evidence: &str,
) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("Invalid task ID".into());
    }
    validate_evidence(evidence)?;
    EffectStore::open(root)
        .and_then(|store| store.transition(id, if succeeded { "success" } else { "failure" }, None))
        .map_err(|e| e.to_string())
}
pub fn reset_resolved_effect(root: &Path, id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("Invalid task ID".into());
    }
    EffectStore::open(root)
        .and_then(|store| store.reset(id))
        .map_err(|e| e.to_string())
}
pub fn effect_records(root: &Path) -> Result<Vec<(String, String, String)>, String> {
    let store = EffectStore::open(root).map_err(|e| e.to_string())?;
    let data = store.read().map_err(|e| e.to_string())?;
    let tasks = data["tasks"].as_object().ok_or("Invalid effect ledger")?;
    let mut result = Vec::new();
    for (id, record) in tasks {
        result.push((
            id.clone(),
            record["effect"].as_str().unwrap_or("unknown").to_owned(),
            record["state"].as_str().unwrap_or("unknown").to_owned(),
        ));
    }
    result.sort();
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub command: String,
    pub needs: Vec<String>,
    pub on: Condition,
    pub retryable: bool,
    pub manual: bool,
    pub breakpoint: bool,
    pub repeat: u8,
    pub repeatable: bool,
    pub rollback: Option<String>,
    pub effect: Effect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Success,
    Failure,
    Always,
}
impl Condition {
    fn parse(value: Option<&Value>) -> Result<Self, String> {
        match value {
            None => Ok(Self::Success),
            Some(Value::String(value)) if value == "success" => Ok(Self::Success),
            Some(Value::String(value)) if value == "failure" => Ok(Self::Failure),
            Some(Value::String(value)) if value == "always" => Ok(Self::Always),
            _ => Err("on must be success, failure, or always".into()),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Always => "always",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Local,
    ExternalTransmission,
    Deployment,
    Payment,
}
impl Effect {
    fn parse(value: Option<&Value>) -> Result<Self, String> {
        match value {
            None => Ok(Self::Local),
            Some(Value::String(value)) if value == "local" => Ok(Self::Local),
            Some(Value::String(value)) if value == "external-transmission" => {
                Ok(Self::ExternalTransmission)
            }
            Some(Value::String(value)) if value == "deployment" => Ok(Self::Deployment),
            Some(Value::String(value)) if value == "payment" => Ok(Self::Payment),
            _ => Err("effect must be local, external-transmission, deployment, or payment".into()),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::ExternalTransmission => "external-transmission",
            Self::Deployment => "deployment",
            Self::Payment => "payment",
        }
    }
    fn external(self) -> bool {
        self != Self::Local
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub tasks: Vec<Task>,
}

impl Plan {
    /// The JSON is entered in the app. No workflow is loaded from a project file.
    pub fn parse(input: &str) -> Result<Self, String> {
        let data: Value = serde_json::from_str(input).map_err(|e| format!("Invalid JSON: {e}"))?;
        let list = data
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or("Expected a tasks array")?;
        if list.is_empty() || list.len() > MAX_TASKS {
            return Err(format!("Expected 1 to {MAX_TASKS} tasks"));
        }
        let mut tasks = Vec::with_capacity(list.len());
        let mut names = HashSet::new();
        for entry in list {
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Task ID is missing")?;
            if id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                || !names.insert(id.to_owned())
            {
                return Err(format!("Invalid or duplicate task ID: {id}"));
            }
            let command = entry
                .get("command")
                .and_then(Value::as_str)
                .ok_or("Command is missing")?;
            if command.trim().is_empty()
                || command.len() > MAX_COMMAND
                || command.chars().any(char::is_control)
            {
                return Err(format!("Invalid command for {id}"));
            }
            let needs = match entry.get("needs") {
                None => Vec::new(),
                Some(value) => value
                    .as_array()
                    .ok_or("needs must be an array")?
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .ok_or("Dependency ID must be text")
                            .map(str::to_owned)
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            };
            if needs.len() > MAX_TASKS || needs.iter().collect::<HashSet<_>>().len() != needs.len()
            {
                return Err(format!("Duplicate dependencies for {id}"));
            }
            let on = Condition::parse(entry.get("on"))?;
            if on == Condition::Failure && needs.is_empty() {
                return Err(format!("Failure task {id} needs a predecessor"));
            }
            let retryable = match entry.get("retryable") {
                None => false,
                Some(value) => value.as_bool().ok_or("retryable must be a boolean")?,
            };
            let manual = match entry.get("manual") {
                None => false,
                Some(value) => value.as_bool().ok_or("manual must be a boolean")?,
            };
            let breakpoint = match entry.get("breakpoint") {
                None => false,
                Some(value) => value.as_bool().ok_or("breakpoint must be a boolean")?,
            };
            let repeat = match entry.get("repeat") {
                None => 1,
                Some(value) => value
                    .as_u64()
                    .filter(|n| (1..=10).contains(n))
                    .ok_or("repeat must be 1 to 10")? as u8,
            };
            let repeatable = match entry.get("repeatable") {
                None => false,
                Some(value) => value.as_bool().ok_or("repeatable must be a boolean")?,
            };
            let rollback = match entry.get("rollback") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let command = value.as_str().ok_or("rollback must be text")?;
                    if command.trim().is_empty()
                        || command.len() > MAX_COMMAND
                        || command.chars().any(char::is_control)
                    {
                        return Err(format!("Invalid rollback for {id}"));
                    }
                    Some(command.to_owned())
                }
            };
            if repeat > 1 && (!repeatable || manual || breakpoint || rollback.is_some()) {
                return Err(format!(
                    "Repeated task {id} requires repeatable and cannot pause or rollback"
                ));
            }
            let effect = Effect::parse(entry.get("effect"))?;
            if command.trim_start().starts_with("@kitweft:")
                && (!manual
                    || effect != Effect::ExternalTransmission
                    || repeat != 1
                    || retryable
                    || rollback.is_some()
                    || demonstration::action(command).is_none_or(|s| s.trim().is_empty()))
            {
                return Err(
                    "Recorded actions require a manual external step with no retry or rollback"
                        .into(),
                );
            }
            tasks.push(Task {
                id: id.into(),
                command: command.into(),
                needs,
                on,
                retryable,
                manual,
                breakpoint,
                repeat,
                repeatable,
                rollback,
                effect,
            });
        }
        for task in &tasks {
            for need in &task.needs {
                if !names.contains(need) {
                    return Err(format!("Missing dependency {need} for {}", task.id));
                }
            }
        }
        let lookup = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), i))
            .collect::<HashMap<_, _>>();
        let mut colors = vec![0_u8; tasks.len()];
        fn visit(
            i: usize,
            tasks: &[Task],
            lookup: &HashMap<&str, usize>,
            colors: &mut [u8],
        ) -> Result<(), String> {
            if colors[i] == 1 {
                return Err(format!("Cycle includes {}", tasks[i].id));
            }
            if colors[i] == 2 {
                return Ok(());
            }
            colors[i] = 1;
            for need in &tasks[i].needs {
                visit(lookup[need.as_str()], tasks, lookup, colors)?;
            }
            colors[i] = 2;
            Ok(())
        }
        for i in 0..tasks.len() {
            visit(i, &tasks, &lookup, &mut colors)?;
        }
        let gated = external_descendants(&tasks);
        for task in &tasks {
            if (task.effect.external() || gated.contains(&task.id))
                && (task.repeat > 1 || task.retryable || task.rollback.is_some())
            {
                return Err(format!(
                    "External task or descendant {} cannot repeat, retry or roll back",
                    task.id
                ));
            }
        }
        Ok(Self { tasks })
    }
}

fn external_descendants(tasks: &[Task]) -> HashSet<String> {
    let mut gated = HashSet::new();
    loop {
        let before = gated.len();
        for task in tasks {
            if task.needs.iter().any(|need| {
                tasks
                    .iter()
                    .any(|parent| parent.id == *need && parent.effect.external())
                    || gated.contains(need)
            }) {
                gated.insert(task.id.clone());
            }
        }
        if gated.len() == before {
            return gated;
        }
    }
}

pub fn editor_nodes(input: &str) -> Result<Vec<Task>, String> {
    let data: Value = serde_json::from_str(input).map_err(|e| format!("Invalid JSON: {e}"))?;
    let tasks = data
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or("Expected a tasks array")?;
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    Plan::parse(input).map(|plan| plan.tasks)
}

/// Update the editable JSON while preserving fields unrelated to the selected node.
fn edit_json(
    input: &str,
    change: impl FnOnce(&mut Vec<Value>) -> Result<(), String>,
) -> Result<String, String> {
    let mut data: Value = serde_json::from_str(input).map_err(|e| format!("Invalid JSON: {e}"))?;
    let tasks = data
        .get_mut("tasks")
        .and_then(Value::as_array_mut)
        .ok_or("Expected a tasks array")?;
    if !tasks.is_empty() {
        Plan::parse(input)?;
    }
    change(tasks)?;
    let has_tasks = !tasks.is_empty();
    let result = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    if has_tasks {
        Plan::parse(&result)?;
    }
    Ok(result)
}

pub fn add_node(input: &str, node: Task) -> Result<String, String> {
    edit_json(input, |tasks| {
        tasks.push(json!({"id":node.id,"command":node.command,"needs":node.needs,"on":node.on.as_str(),"retryable":node.retryable,"manual":node.manual,"breakpoint":node.breakpoint,"repeat":node.repeat,"repeatable":node.repeatable,"rollback":node.rollback,"effect":node.effect.as_str()}));
        Ok(())
    })
}

pub fn edit_node(input: &str, previous_id: &str, node: Task) -> Result<String, String> {
    edit_json(input, |tasks| {
        let selected = tasks
            .iter()
            .position(|item| item["id"].as_str() == Some(previous_id))
            .ok_or("Selected task changed. Select it again")?;
        let Some(object) = tasks[selected].as_object_mut() else {
            return Err("Task must be an object".into());
        };
        object.insert("id".into(), json!(node.id));
        object.insert("command".into(), json!(node.command));
        object.insert("needs".into(), json!(node.needs));
        object.insert("on".into(), json!(node.on.as_str()));
        object.insert("retryable".into(), json!(node.retryable));
        object.insert("manual".into(), json!(node.manual));
        object.insert("breakpoint".into(), json!(node.breakpoint));
        object.insert("repeat".into(), json!(node.repeat));
        object.insert("repeatable".into(), json!(node.repeatable));
        object.insert("rollback".into(), json!(node.rollback));
        object.insert("effect".into(), json!(node.effect.as_str()));
        for task in tasks {
            if let Some(needs) = task.get_mut("needs").and_then(Value::as_array_mut) {
                for need in needs {
                    if need.as_str() == Some(previous_id) {
                        *need = json!(node.id);
                    }
                }
            }
        }
        Ok(())
    })
}

pub fn remove_node(input: &str, id: &str) -> Result<String, String> {
    edit_json(input, |tasks| {
        let selected = tasks
            .iter()
            .position(|item| item["id"].as_str() == Some(id))
            .ok_or("Selected task changed. Select it again")?;
        tasks.remove(selected);
        for task in tasks {
            if let Some(needs) = task.get_mut("needs").and_then(Value::as_array_mut) {
                needs.retain(|need| need.as_str() != Some(id));
            }
        }
        Ok(())
    })
}

const MAX_TEMPLATE: usize = 64 * 1024;

/// Translate only recognized local actions. Shell operators come from this function, never the input.
pub fn terminal_draft(root: &Path, instruction: &str) -> Result<String, &'static str> {
    if instruction.len() > 512 || instruction.chars().any(char::is_control) {
        return Err("Use one short line to describe a command");
    }
    let phrase = instruction.trim().to_lowercase();
    let phrase = phrase.trim_end_matches('.').trim_end_matches("해줘").trim();
    let command = match phrase {
        "git status" | "show changes" | "깃 상태" | "변경 사항 확인" | "변경사항 확인" => {
            "git status --short --branch"
        }
        "recent commits" | "show recent commits" | "최근 커밋" | "최근 커밋 확인" => {
            "git --no-pager log -10 --oneline"
        }
        "current branch" | "현재 브랜치" | "현재 브랜치 확인" => {
            "git branch --show-current"
        }
        "current directory" | "현재 경로" | "현재 폴더 확인" => {
            if cfg!(windows) {
                "cd"
            } else {
                "pwd"
            }
        }
        _ => {
            let plan = draft(root, instruction)
                .and_then(|text| Plan::parse(&text))
                .map_err(
                    |_| "No matching command. Check the project and try rust test or npm test.",
                )?;
            if plan
                .tasks
                .windows(2)
                .any(|pair| pair[1].needs.as_slice() != std::slice::from_ref(&pair[0].id))
            {
                return Err("Use Workflows for parallel actions");
            }
            return Ok(plan
                .tasks
                .into_iter()
                .map(|t| t.command)
                .collect::<Vec<_>>()
                .join(" && "));
        }
    };
    Ok(command.into())
}

/// Build a local draft from known actions. No input text is substituted into a shell.
pub fn draft(root: &Path, instruction: &str) -> Result<String, String> {
    if instruction.len() > 512 || instruction.chars().any(char::is_control) {
        return Err("Use one short line to describe the workflow".into());
    }
    let words = instruction.trim().to_lowercase();
    let (engine, words) = if let Some(words) = words.strip_prefix("rust ") {
        ("rust", words)
    } else if let Some(words) = words.strip_prefix("npm ") {
        ("npm", words)
    } else {
        match (
            root.join("Cargo.toml").is_file(),
            root.join("package.json").is_file(),
        ) {
            (true, false) => ("rust", words.as_str()),
            (false, true) => ("npm", words.as_str()),
            _ => return Err("Start with rust or npm to choose a toolchain".into()),
        }
    };
    let profiles = crate::session::profiles(root);
    if engine == "rust" && !profiles.contains(&"cargo test") {
        return Err("This folder has no Cargo.toml".into());
    }
    let sequence = words
        .replace(" and then ", " then ")
        .replace(" then ", ",")
        .replace("하고 ", ",")
        .replace(" 후 ", ",")
        .replace(" 다음 ", ",")
        .replace("그리고 ", ",")
        .replace('→', ",");
    let mut previous: Vec<String> = Vec::new();
    let mut tasks = Vec::new();
    let mut ids = HashSet::new();
    for stage in sequence.split(',') {
        let group = stage
            .replace(" in parallel with ", " + ")
            .replace(" 동시에 ", " + ");
        let mut next = Vec::new();
        for step in group.split('+') {
            let step = step
                .trim()
                .trim_end_matches('.')
                .trim_end_matches("해줘")
                .trim_end_matches("하기")
                .trim();
            let action=match step {
                "build"|"빌드"=>"build",
                "test"|"run tests"|"테스트"=>"test",
                "lint"|"린트"=>"lint",
                "check"|"검사"=>"check",
                "check formatting"|"포맷 검사"=>"format",
                _=>return Err("Unknown action. Use build, test, check, lint or check formatting. Use then for order or + for parallel steps.".into()),
            };
            if !ids.insert(action) {
                return Err("Repeated actions need explicit repetition settings".into());
            }
            let command = match (engine, action) {
                ("rust", "build") => "cargo build",
                ("rust", "test") => "cargo test",
                ("rust", "check") => "cargo check",
                ("rust", "lint") => "cargo clippy",
                ("rust", "format") => "cargo fmt --all --check",
                ("npm", "test") if profiles.contains(&"npm test") => "npm test",
                ("npm", "build") if profiles.contains(&"npm run build") => "npm run build",
                _ => return Err(format!("No supported {engine} profile for {action}")),
            };
            tasks.push(json!({"id":action,"command":command,"needs":previous}));
            next.push(action.to_owned());
        }
        previous = next;
    }
    let text = serde_json::to_string_pretty(&json!({"tasks":tasks})).map_err(|e| e.to_string())?;
    Plan::parse(&text)?;
    Ok(text)
}

pub fn templates_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".kitweft/workflows"))
}
fn template_path(dir: &Path, name: &str) -> io::Result<PathBuf> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a short template name with letters, digits, _ or -",
        ));
    }
    Ok(dir.join(format!("{name}.json")))
}
/// Save an explicitly validated template under user settings. Never replace one silently.
pub fn save_template(dir: &Path, name: &str, input: &str) -> io::Result<()> {
    let path = template_path(dir, name)?;
    if input.len() > MAX_TEMPLATE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Workflow template exceeds 64 KiB",
        ));
    }
    Plan::parse(input).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    fs::create_dir_all(dir)?;
    if dir.symlink_metadata()?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Template folder is a symlink",
        ));
    }
    let temp = dir.join(format!(".{}-{}.tmp", name, std::process::id()));
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| -> io::Result<()> {
        use std::io::Write;
        output.write_all(input.as_bytes())?;
        output.sync_all()?;
        fs::hard_link(&temp, &path)?;
        Ok(())
    })();
    let _ = fs::remove_file(temp);
    result
}

pub fn load_template(dir: &Path, name: &str) -> io::Result<String> {
    if dir.symlink_metadata()?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Template folder is a symlink",
        ));
    }
    let path = template_path(dir, name)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_TEMPLATE as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Template is not a small regular file",
        ));
    }
    let input = fs::read_to_string(path)?;
    Plan::parse(&input).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(input)
}

pub fn list_templates(dir: &Path) -> io::Result<Vec<String>> {
    if dir
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Template folder is a symlink",
        ));
    }
    let entries = match fs::read_dir(dir) {
        Ok(items) => items,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if template_path(dir, stem).is_ok() {
            names.push(stem.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
    Cancelled,
    Paused,
    RollingBack,
    RolledBack,
    RollbackFailed,
    NeedsReconciliation,
    Abandoned,
}

fn condition_met(task: &Task, states: &HashMap<String, State>) -> bool {
    let mut dependencies = task.needs.iter().map(|id| states[id]);
    match task.on {
        Condition::Success => dependencies.clone().all(|state| state == State::Passed),
        Condition::Failure => {
            dependencies
                .clone()
                .all(|state| matches!(state, State::Passed | State::Failed))
                && dependencies.clone().any(|state| state == State::Failed)
        }
        Condition::Always => {
            dependencies.all(|state| matches!(state, State::Passed | State::Failed))
        }
    }
}

pub struct Step {
    pub attempt: i64,
    recorded: Option<State>,
    pub task: Task,
    pub state: State,
    pub log: Transcript,
    pub exit_code: Option<i32>,
    terminal: Option<Terminal>,
    released: bool,
    pub completed_iterations: u8,
    pub started: bool,
    started_at: Option<Instant>,
    external_gate: bool,
    pub external_evidence: Option<String>,
    pub recovered: bool,
}
fn align_existing_record(
    store: &EffectStore,
    step: &mut Step,
    workflow: &str,
    error: io::Error,
) -> String {
    if let Ok(Some(state)) = store.resolved_state(&step.task, workflow)
        && matches!(state, State::Passed | State::Failed | State::Abandoned)
    {
        step.state = state;
        return format!(
            "External outcome was already recorded elsewhere as {state:?}. Review the saved record"
        );
    }
    error.to_string()
}

pub struct Runner {
    activity: Option<activity::Activity>,
    pub activity_failed: bool,
    root: PathBuf,
    effects: Option<EffectStore>,
    workflow_fingerprint: String,
    pub steps: Vec<Step>,
    cancelled: bool,
}

impl Runner {
    /// Call only after an explicit Run action. The root is the selected workspace.
    pub fn new(root: &Path, plan: Plan) -> io::Result<Self> {
        let mut runner = Self::new_with_settings(root, plan, None)?;
        if !cfg!(test) {
            runner.activity = crate::usage::Ledger::local_path()
                .and_then(|db| activity::Activity::start(&runner.root, db))
                .ok();
            runner.activity_failed = runner.activity.is_none();
            runner.checkpoint();
        }
        Ok(runner)
    }
    fn new_with_settings(root: &Path, plan: Plan, settings: Option<&Path>) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Workspace is not a directory",
            ));
        }
        let gated = external_descendants(&plan.tasks);
        let workflow_fingerprint = workflow_fingerprint(&plan.tasks);
        if plan.tasks.iter().any(|task| {
            (task.effect.external() || gated.contains(&task.id))
                && (task.repeat > 1 || task.retryable || task.rollback.is_some())
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "External task or descendant cannot repeat, retry or roll back",
            ));
        }
        let effects = Some(match settings {
            Some(settings) => EffectStore::at(&root, settings)?,
            None => EffectStore::open(&root)?,
        });
        let ledger = effects.as_ref().map(EffectStore::read).transpose()?;
        let steps = plan.tasks.into_iter().map(|task| -> io::Result<Step> {
            let external_gate = gated.contains(&task.id);
            let record = ledger.as_ref().and_then(|data| data["tasks"].get(&task.id));
            if record.is_some() && !task.effect.external() {
                return Err(io::Error::other("This task ID has an external outcome record. Restore its effect category or reconcile and reset it explicitly"));
            }
            let state = if task.effect.external() {
                match record {
                    None => State::Pending,
                    Some(record) if record["effect"].as_str() == Some(task.effect.as_str())
                        && record["fingerprint"].as_str() == Some(fingerprint(&task).as_str())
                        && record["workflow"].as_str() == Some(workflow_fingerprint.as_str()) => {
                        match record["state"].as_str() {
                            Some("unknown") => State::NeedsReconciliation,
                            Some("success") => State::Passed,
                            Some("failure") => State::Failed,
                            Some("abandoned") => State::Abandoned,
                            _ => return Err(io::Error::other("Invalid external outcome record")),
                        }
                    }
                    Some(_) => return Err(io::Error::other("External task ID has a different prior command. Reconcile or reset its outcome explicitly")),
                }
            } else { State::Pending };
            Ok(Step {
                attempt:1, recorded:None, task, state, log: Transcript::default(), exit_code: None, terminal: None,
                released: false, completed_iterations: u8::from(state == State::Passed),
                started: record.is_some(), started_at: None, external_gate,
                external_evidence: None, recovered: record.is_some(),
            })
        }).collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            root,
            effects,
            workflow_fingerprint,
            activity: None,
            activity_failed: false,
            steps,
            cancelled: false,
        })
    }
    pub fn busy(&self) -> bool {
        !self.cancelled
            && (self
                .steps
                .iter()
                .any(|step| matches!(step.state, State::Running | State::RollingBack))
                || (self.steps.iter().any(|step| step.state == State::Pending)
                    && !self.steps.iter().any(|step| {
                        matches!(step.state, State::Paused | State::NeedsReconciliation)
                    })))
    }
    pub fn tick(&mut self) {
        for step in &mut self.steps {
            if !matches!(step.state, State::Running | State::RollingBack) {
                continue;
            }
            let Some(term) = &mut step.terminal else {
                step.state = if step.task.effect.external() {
                    State::NeedsReconciliation
                } else if step.state == State::RollingBack {
                    State::RollbackFailed
                } else {
                    State::Failed
                };
                continue;
            };
            if step.task.effect.external()
                && step
                    .started_at
                    .is_some_and(|at| at.elapsed() >= EXTERNAL_TIMEOUT)
            {
                step.log
                    .push(b"\nExternal command timed out; reconcile outcome independently");
                let _ = term.stop();
                step.terminal = None;
                step.state = State::NeedsReconciliation;
                continue;
            }
            match term.read_available() {
                Ok(bytes) => step.log.push(&bytes),
                Err(error) => {
                    step.log.push(format!("\nRead error: {error}").as_bytes());
                    let _ = term.stop();
                    step.state = if step.task.effect.external() {
                        State::NeedsReconciliation
                    } else if step.state == State::RollingBack {
                        State::RollbackFailed
                    } else {
                        State::Failed
                    };
                    step.terminal = None;
                    continue;
                }
            }
            match term.try_wait() {
                Ok(Some(status)) => {
                    // shortcut: final drain caps at 1 MiB; enlarge when large output streaming is needed.
                    for _ in 0..16 {
                        match term.read_available() {
                            Ok(tail) if tail.is_empty() => break,
                            Ok(tail) => step.log.push(&tail),
                            Err(error) => {
                                step.log
                                    .push(format!("\nFinal read error: {error}").as_bytes());
                                break;
                            }
                        }
                    }
                    step.exit_code = status.code();
                    step.state = if step.task.effect.external() {
                        State::NeedsReconciliation
                    } else if step.state == State::RollingBack {
                        if status.success() {
                            State::RolledBack
                        } else {
                            State::RollbackFailed
                        }
                    } else if status.success() {
                        step.completed_iterations += 1;
                        if step.completed_iterations < step.task.repeat {
                            State::Pending
                        } else {
                            State::Passed
                        }
                    } else {
                        State::Failed
                    };
                    step.terminal = None;
                }
                Ok(None) => {}
                Err(error) => {
                    step.log
                        .push(format!("\nProcess error: {error}").as_bytes());
                    let _ = term.stop();
                    step.state = if step.task.effect.external() {
                        State::NeedsReconciliation
                    } else if step.state == State::RollingBack {
                        State::RollbackFailed
                    } else {
                        State::Failed
                    };
                    step.terminal = None;
                }
            }
        }
        self.checkpoint();
        let mut states = self
            .steps
            .iter()
            .map(|step| (step.task.id.clone(), step.state))
            .collect::<HashMap<_, _>>();
        loop {
            let mut changed = false;
            for step in &mut self.steps {
                if step.state == State::Pending
                    && step.task.needs.iter().all(|name| {
                        !matches!(
                            states[name],
                            State::Pending
                                | State::Running
                                | State::Paused
                                | State::NeedsReconciliation
                        )
                    })
                    && (!condition_met(&step.task, &states)
                        || step.task.needs.iter().any(|name| {
                            matches!(
                                states[name],
                                State::Skipped | State::Cancelled | State::Abandoned
                            )
                        }))
                {
                    step.state = State::Skipped;
                    states.insert(step.task.id.clone(), State::Skipped);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut count = self
            .steps
            .iter()
            .filter(|step| matches!(step.state, State::Running | State::RollingBack))
            .count();
        if self.cancelled {
            return;
        }
        for step in &mut self.steps {
            if count >= crate::resources::limit(MAX_RUNNING) {
                break;
            }
            if step.state != State::Pending || !condition_met(&step.task, &states) {
                continue;
            }
            if (step.task.manual || step.task.breakpoint || step.external_gate) && !step.released {
                step.state = State::Paused;
                continue;
            }
            step.exit_code = None;
            let permission = crate::policy::check(&self.root, crate::policy::Action::Workflow)
                .and_then(|()| {
                    if step.task.effect.external() {
                        crate::policy::check_for(
                            &self.root,
                            crate::policy::Actor::Automation,
                            crate::policy::Action::Transfer,
                        )
                    } else {
                        Ok(())
                    }
                });
            if let Err(error) = permission {
                step.log
                    .push(format!("Launch denied before command: {error}").as_bytes());
                step.state = State::Failed;
                continue;
            }
            if step.task.effect.external() {
                let claim = self
                    .effects
                    .as_ref()
                    .ok_or_else(|| io::Error::other("Effect ledger unavailable"))
                    .and_then(|store| store.claim(&step.task, &self.workflow_fingerprint));
                if let Err(error) = claim {
                    step.log
                        .push(format!("External launch blocked: {error}").as_bytes());
                    step.state = State::Abandoned;
                    continue;
                }
            }
            if demonstration::action(&step.task.command).is_some() {
                step.started = true;
                step.state = State::NeedsReconciliation;
                step.log.push(b"Perform the reviewed action in External tools, then confirm the observed outcome. No command was launched.");
                continue;
            }
            match Terminal::service(&self.root, 120, 24, &step.task.command) {
                Ok(term) => {
                    step.terminal = Some(term);
                    step.started = true;
                    step.started_at = Some(Instant::now());
                    step.state = State::Running;
                    count += 1;
                }
                Err(error) => {
                    step.log.push(format!("Launch error: {error}").as_bytes());
                    step.state = if step.task.effect.external() {
                        State::NeedsReconciliation
                    } else {
                        State::Failed
                    };
                }
            }
        }
        self.checkpoint();
    }
    pub fn paused(&self) -> Vec<(&str, &str)> {
        self.steps
            .iter()
            .filter(|step| step.state == State::Paused)
            .map(|step| {
                (
                    step.task.id.as_str(),
                    if step.task.manual {
                        "manual step"
                    } else if step.external_gate {
                        "external predecessor review"
                    } else {
                        "breakpoint"
                    },
                )
            })
            .collect()
    }
    pub fn rollback_preview(&self, id: &str) -> Result<&str, String> {
        if self.steps.iter().any(|step| {
            matches!(
                step.state,
                State::Pending | State::Running | State::Paused | State::RollingBack
            )
        }) {
            return Err("Wait for the workflow to finish or cancel it".into());
        }
        let selected = self
            .steps
            .iter()
            .find(|step| step.task.id == id)
            .ok_or("Task not found")?;
        if selected.task.effect.external() || selected.external_gate {
            return Err(
                "External effects and their descendants cannot roll back automatically".into(),
            );
        }
        if selected.state != State::Passed
            || selected.exit_code != Some(0)
            || selected.completed_iterations != 1
        {
            return Err("Only a completed, verified single execution can roll back".into());
        }
        let mut descendants = HashSet::from([id]);
        loop {
            let before = descendants.len();
            for step in &self.steps {
                if step
                    .task
                    .needs
                    .iter()
                    .any(|need| descendants.contains(need.as_str()))
                {
                    if matches!(
                        step.state,
                        State::Passed
                            | State::Failed
                            | State::RollbackFailed
                            | State::NeedsReconciliation
                    ) || (matches!(step.state, State::Cancelled | State::Abandoned)
                        && step.started)
                    {
                        return Err(
                            "A dependent task already ran. Roll it back first or review manually"
                                .into(),
                        );
                    }
                    descendants.insert(step.task.id.as_str());
                }
            }
            if descendants.len() == before {
                break;
            }
        }
        selected
            .task
            .rollback
            .as_deref()
            .ok_or("This task has no declared rollback command".into())
    }
    pub fn begin_rollback(&mut self, id: &str, reviewed_command: &str) -> Result<(), String> {
        if self.rollback_preview(id)? != reviewed_command {
            return Err("Rollback command changed. Preview again".into());
        }
        crate::policy::check(&self.root, crate::policy::Action::Workflow)
            .map_err(|e| e.to_string())?;
        let terminal = Terminal::service(&self.root, 120, 24, reviewed_command)
            .map_err(|e| format!("Rollback launch failed: {e}"))?;
        let step = self
            .steps
            .iter_mut()
            .find(|step| step.task.id == id)
            .ok_or("Task not found")?;
        step.log.push(b"\nRollback started\n");
        step.exit_code = None;
        step.terminal = Some(terminal);
        step.state = State::RollingBack;
        self.cancelled = false;
        self.checkpoint();
        Ok(())
    }
    pub fn resume(&mut self, id: &str) -> Result<(), String> {
        if self.cancelled {
            return Err("Cancelled runs cannot resume".into());
        }
        let step = self
            .steps
            .iter_mut()
            .find(|step| step.task.id == id)
            .ok_or("Task not found")?;
        if step.state != State::Paused {
            return Err("Task is not paused".into());
        }
        step.released = true;
        step.state = State::Pending;
        self.checkpoint();
        Ok(())
    }
    pub fn needs_reconciliation(&self) -> Vec<&str> {
        self.steps
            .iter()
            .filter(|step| step.state == State::NeedsReconciliation)
            .map(|step| step.task.id.as_str())
            .collect()
    }
    pub fn reconcile(&mut self, id: &str, succeeded: bool, evidence: &str) -> Result<(), String> {
        validate_evidence(evidence)?;
        let step = self
            .steps
            .iter_mut()
            .find(|step| step.task.id == id)
            .ok_or("Task not found")?;
        if step.state != State::NeedsReconciliation {
            return Err("This task does not need reconciliation".into());
        }
        let store = self.effects.as_ref().ok_or("Effect ledger unavailable")?;
        if let Err(error) = store.transition(
            id,
            if succeeded { "success" } else { "failure" },
            Some(&fingerprint(&step.task)),
        ) {
            return Err(align_existing_record(
                store,
                step,
                &self.workflow_fingerprint,
                error,
            ));
        }
        step.external_evidence = Some(evidence.to_owned());
        step.state = if succeeded {
            State::Passed
        } else {
            State::Failed
        };
        self.checkpoint();
        Ok(())
    }
    pub fn abandon(&mut self, id: &str) -> Result<(), String> {
        let step = self
            .steps
            .iter_mut()
            .find(|step| step.task.id == id)
            .ok_or("Task not found")?;
        if step.state != State::NeedsReconciliation {
            return Err("This task does not need reconciliation".into());
        }
        let store = self.effects.as_ref().ok_or("Effect ledger unavailable")?;
        if let Err(error) = store.transition(id, "abandoned", Some(&fingerprint(&step.task))) {
            return Err(align_existing_record(
                store,
                step,
                &self.workflow_fingerprint,
                error,
            ));
        }
        step.state = State::Abandoned;
        self.checkpoint();
        Ok(())
    }
    pub fn cancel(&mut self) {
        self.cancelled = true;
        for step in &mut self.steps {
            if matches!(
                step.state,
                State::Pending | State::Running | State::Paused | State::RollingBack
            ) {
                if let Some(mut term) = step.terminal.take() {
                    let _ = term.stop();
                    if let Ok(tail) = term.read_available() {
                        step.log.push(&tail);
                    }
                }
                step.state = if step.task.effect.external() && step.state == State::Running {
                    State::NeedsReconciliation
                } else if step.state == State::RollingBack {
                    State::RollbackFailed
                } else {
                    State::Cancelled
                };
            }
        }
        self.checkpoint();
    }
    pub fn retry(&mut self, id: &str) -> Result<(), String> {
        if self.busy() {
            return Err("Wait for this run to finish or cancel it".into());
        }
        let selected = self
            .steps
            .iter()
            .position(|step| step.task.id == id)
            .ok_or("Task not found")?;
        if self.steps[selected].task.effect.external() || self.steps[selected].external_gate {
            return Err("External effects and their descendants cannot retry".into());
        }
        if !matches!(self.steps[selected].state, State::Failed | State::Cancelled) {
            return Err("Only failed or cancelled tasks can be retried".into());
        }
        if self.steps[selected].task.repeat > 1 {
            return Err(
                "Repeated task may already have side effects. Start a new reviewed run".into(),
            );
        }
        if !self.steps[selected].task.retryable {
            return Err("This task did not opt in to retry. Start a new reviewed run".into());
        }
        let states = self
            .steps
            .iter()
            .map(|step| (step.task.id.clone(), step.state))
            .collect::<HashMap<_, _>>();
        if !condition_met(&self.steps[selected].task, &states) {
            return Err("Retry its dependency first".into());
        }
        let mut reset = HashSet::from([id.to_owned()]);
        loop {
            let before = reset.len();
            for step in &self.steps {
                if (matches!(
                    step.state,
                    State::Passed
                        | State::Failed
                        | State::NeedsReconciliation
                        | State::RolledBack
                        | State::RollbackFailed
                ) || (step.task.effect.external() && step.started))
                    && step.task.needs.iter().any(|need| reset.contains(need))
                {
                    return Err(
                        "A dependent task already ran or has an unknown external outcome".into(),
                    );
                }
                if matches!(step.state, State::Skipped | State::Cancelled)
                    && step.task.needs.iter().any(|n| reset.contains(n))
                {
                    reset.insert(step.task.id.clone());
                }
            }
            if before == reset.len() {
                break;
            }
        }
        for step in &mut self.steps {
            if reset.contains(&step.task.id)
                && step.state == State::Cancelled
                && !step.task.retryable
            {
                return Err(format!(
                    "Cancelled task {} did not opt in to retry",
                    step.task.id
                ));
            }
        }
        for step in &mut self.steps {
            if reset.contains(&step.task.id) {
                step.state = State::Pending;
                step.exit_code = None;
                step.log = Transcript::default();
                step.released = false;
                step.completed_iterations = 0;
                step.started = false;
            }
        }
        self.cancelled = false;
        self.checkpoint();
        Ok(())
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::{Duration, Instant};
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "kitweft-flow-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        p.canonicalize().unwrap()
    }
    #[test]
    fn preview_only_current_exact_recorded_action() {
        use crate::extensions::Kind;
        let dir = temp();
        let mut demo = demonstration::Recording::default();
        demo.append(&Kind::Blender).unwrap();
        let text = demo.draft().unwrap();
        let mut active = runner(&dir, Plan::parse(&text).unwrap());
        active.tick();
        assert_eq!(demonstration::preview_kind(&active.steps[0]), None);
        active.resume("demo_1").unwrap();
        active.tick();
        assert_eq!(
            demonstration::preview_kind(&active.steps[0]),
            Some(Kind::Blender)
        );
        let recovered = runner(&dir, Plan::parse(&text).unwrap());
        assert!(recovered.steps[0].recovered);
        assert_eq!(demonstration::preview_kind(&recovered.steps[0]), None);
        active
            .reconcile("demo_1", true, "Verified selected file")
            .unwrap();
        assert_eq!(demonstration::preview_kind(&active.steps[0]), None);
        drop((active, recovered));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recorded_unity_and_docker_steps_require_fresh_manual_approval() {
        use crate::extensions::Kind;
        for kind in [Kind::Unity, Kind::Docker, Kind::Compose] {
            let dir = temp();
            let mut recording = demonstration::Recording::default();
            recording.append(&kind).unwrap();
            let mut active = runner(&dir, Plan::parse(&recording.draft().unwrap()).unwrap());
            active.tick();
            assert_eq!(active.steps[0].state, State::Paused);
            assert_eq!(demonstration::preview_kind(&active.steps[0]), None);
            active.resume("demo_1").unwrap();
            active.tick();
            assert_eq!(demonstration::preview_kind(&active.steps[0]), Some(kind));
            assert!(active.steps[0].terminal.is_none());
            drop(active);
            fs::remove_dir_all(dir).unwrap();
        }
    }
    #[test]
    fn recorded_actions_never_run_as_shell_commands() {
        use crate::extensions::Kind;
        let mut demo = demonstration::Recording::default();
        assert!(demo.append(&Kind::Custom(vec!["secret".into()])).is_err());
        demo.append(&Kind::Code).unwrap();
        demo.append(&Kind::Blender).unwrap();
        let text = demo.draft().unwrap();
        assert!(!text.contains("secret"));
        assert!(Plan::parse(&text.replace("external-transmission", "local")).is_err());
        let dir = temp();
        let text = text.replace(
            "Open workspace in VS Code",
            "test; echo unexpected > marker",
        );
        let mut run = runner(&dir, Plan::parse(&text).unwrap());
        run.tick();
        assert_eq!(run.steps[0].state, State::Paused);
        run.resume("demo_1").unwrap();
        run.tick();
        assert!(run.steps[0].terminal.is_none());
        assert_eq!(demonstration::preview_kind(&run.steps[0]), None);
        assert_eq!(run.steps[0].state, State::NeedsReconciliation);
        assert_eq!(run.steps[1].state, State::Pending);
        assert!(!dir.join("marker").exists());
        run.reconcile("demo_1", true, "Observed editor window")
            .unwrap();
        run.tick();
        assert_eq!(run.steps[1].state, State::Paused);
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn terminal_drafts_preserve_sequence_and_reject_untrusted_syntax() {
        let dir = temp();
        fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert_eq!(
            terminal_draft(&dir, "검사 후 테스트해줘").unwrap(),
            "cargo check && cargo test"
        );
        assert_eq!(
            terminal_draft(&dir, "Rust check then run tests").unwrap(),
            "cargo check && cargo test"
        );
        assert_eq!(
            terminal_draft(&dir, "변경 사항 확인해줘").unwrap(),
            "git status --short --branch"
        );
        for text in [
            "test + lint",
            "lint then build + test",
            "git status; echo injected",
            "test\nexit",
            "$(pwd)",
            "test && echo ok",
        ] {
            assert!(terminal_draft(&dir, text).is_err(), "{text}");
        }
        fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"touch marker"}}"#,
        )
        .unwrap();
        assert!(terminal_draft(&dir, "test").is_err());
        assert_eq!(terminal_draft(&dir, "npm test").unwrap(), "npm test");
        assert!(!dir.join("marker").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn natural_language_drafts_only_use_local_known_profiles() {
        let dir = temp();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        let a = draft(&dir, "Rust check + lint then run tests").unwrap();
        let b = draft(&dir, "검사 + 린트 후 테스트해줘").unwrap();
        assert_eq!(a, b);
        assert_eq!(Plan::parse(&a).unwrap().tasks[2].needs, ["check", "lint"]);
        for input in [
            "build then",
            "lint && echo test",
            "deploy",
            "test then test",
            "test +",
        ] {
            assert!(draft(&dir, input).is_err());
        }
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"touch marker"}}"#,
        )
        .unwrap();
        assert!(draft(&dir, "test").is_err());
        assert!(draft(&dir, "npm test").unwrap().contains("npm test"));
        assert!(draft(&dir, "npm build").is_err());
        assert!(!dir.join("marker").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn runner(root: &Path, plan: Plan) -> Runner {
        Runner::new_with_settings(root, plan, Some(&root.join("settings"))).unwrap()
    }
    #[test]
    fn activity_survives_reopen_without_leaking_commands_or_replaying_on_failure() {
        let root = temp();
        let path = root.join("test.sqlite");
        let plan = Plan::parse(r#"{"tasks":[{"id":"secret","command":"echo sensitive","manual":true,"retryable":true}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.activity = Some(activity::Activity::start(&root, path.clone()).unwrap());
        run.checkpoint();
        run.tick();
        run.tick();
        assert_eq!(run.steps[0].state, State::Paused);
        run.resume("secret").unwrap();
        run.cancel();
        run.retry("secret").unwrap();
        run.tick();
        assert_eq!(run.steps[0].attempt, 2);
        assert!(!run.activity_failed);
        let id = run.activity_label();
        let db = crate::usage::Ledger::open(&path).unwrap();
        let project = crate::usage::project_id(&root);
        let rows = db.timeline(project, None, 100).unwrap();
        assert_eq!(rows.len(), 7);
        assert!(rows.iter().all(|row| row.summary.starts_with(&id)
            && !row.summary.contains("secret")
            && !row.summary.contains("sensitive")));
        assert!(
            rows.iter()
                .any(|row| row.summary.ends_with("attempt 1 · released"))
        );
        assert!(
            rows.iter()
                .any(|row| row.summary.ends_with("attempt 2 · retry queued"))
        );
        assert!(
            db.timeline(project, Some(crate::usage::Source::Claude), 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            db.timeline(project.wrapping_add(1), None, 10)
                .unwrap()
                .is_empty()
        );
        db.query("CREATE TRIGGER refuse_event BEFORE INSERT ON flow_events BEGIN SELECT RAISE(ABORT,'test'); END",&[]).unwrap();
        run.cancel();
        assert!(run.activity_failed);
        assert_eq!(run.steps[0].state, State::Cancelled);
        assert!(!run.steps[0].started);
        drop(db);
        drop(run);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn validates_dependencies_and_cycles() {
        for input in [
            r#"{"tasks":[]}"#,
            r#"{"tasks":[{"id":"a","command":"echo hi","needs":["missing"]}]}"#,
            r#"{"tasks":[{"id":"a","command":"echo a","needs":["b"]},{"id":"b","command":"echo b","needs":["a"]}]}"#,
            r#"{"tasks":[{"id":"a","command":"echo a\nrm -rf /"}]}"#,
        ] {
            assert!(Plan::parse(input).is_err(), "{input}");
        }
    }
    #[test]
    fn validates_conditions_and_retry_flag() {
        for input in [
            r#"{"tasks":[{"id":"a","command":"true","on":"failure"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","on":"maybe"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","on":null}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","retryable":"yes"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","manual":"yes"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","breakpoint":1}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","repeat":11,"repeatable":true}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","repeat":2}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","repeat":2,"repeatable":true,"rollback":"true"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"payment","retryable":true}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"deployment","rollback":"true"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"external-transmission"},{"id":"b","command":"true","needs":["a"],"repeat":2,"repeatable":true}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"external-transmission"},{"id":"b","command":"true","needs":["a"],"retryable":true}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"payment"},{"id":"b","command":"true","needs":["a"],"rollback":"true"}]}"#,
            r#"{"tasks":[{"id":"a","command":"true","effect":"wire-transfer"}]}"#,
        ] {
            assert!(Plan::parse(input).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn external_fixture_requires_reconciliation_and_manual_dependent_release() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"send","command":"printf fixture","effect":"external-transmission"},{"id":"after","command":"printf reviewed > marker","needs":["send"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.steps[0].state, State::NeedsReconciliation);
        assert_eq!(run.needs_reconciliation(), ["send"]);
        assert_eq!(run.steps[1].state, State::Pending);
        assert!(!root.join("marker").exists());
        assert!(run.retry("send").is_err());
        assert!(run.reconcile("send", true, "short").is_err());
        run.reconcile("send", true, "fixture log checked separately")
            .unwrap();
        run.tick();
        assert_eq!(run.steps[1].state, State::Paused);
        assert!(!root.join("marker").exists());
        run.resume("after").unwrap();
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.steps[1].state, State::Passed);
        assert!(root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn external_timeout_does_not_claim_failure_or_replay() {
        let root = temp();
        let plan =
            Plan::parse(r#"{"tasks":[{"id":"send","command":"sleep 5","effect":"deployment"}]}"#)
                .unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        assert_eq!(run.steps[0].state, State::Running);
        run.steps[0].started_at = Some(Instant::now() - Duration::from_secs(61));
        run.tick();
        assert_eq!(run.steps[0].state, State::NeedsReconciliation);
        assert!(run.retry("send").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn cancelled_external_fixture_requires_reconciliation() {
        let root = temp();
        let plan =
            Plan::parse(r#"{"tasks":[{"id":"deploy","command":"sleep 5","effect":"deployment"}]}"#)
                .unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        assert_eq!(run.steps[0].state, State::Running);
        run.cancel();
        assert_eq!(run.steps[0].state, State::NeedsReconciliation);
        assert!(run.retry("deploy").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn failure_handler_after_external_failure_still_pauses() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"send","command":"exit 7","effect":"external-transmission"},{"id":"handler","command":"printf bad > marker","needs":["send"],"on":"failure"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.steps[0].state, State::NeedsReconciliation);
        run.reconcile("send", false, "External fixture verified absent")
            .unwrap();
        run.tick();
        assert_eq!(run.steps[1].state, State::Paused);
        assert!(!root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn unknown_external_outcome_can_only_stop_dependents() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"payment","command":"true","effect":"payment"},{"id":"notify","command":"true","needs":["payment"],"on":"always"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.effects
            .as_ref()
            .unwrap()
            .claim(&run.steps[0].task, &run.workflow_fingerprint)
            .unwrap();
        run.steps[0].state = State::NeedsReconciliation;
        run.tick();
        assert_eq!(run.steps[1].state, State::Pending);
        run.abandon("payment").unwrap();
        run.tick();
        assert_eq!(run.steps[0].state, State::Abandoned);
        assert_eq!(run.steps[1].state, State::Skipped);
        assert!(run.retry("payment").is_err());
        let store = run.effects.as_ref().unwrap();
        assert!(store.reset("payment").is_err());
        let plan = Plan::parse(r#"{"tasks":[{"id":"payment","command":"true","effect":"payment"},{"id":"notify","command":"true","needs":["payment"],"on":"always"}]}"#).unwrap();
        let recovered = runner(&root, plan.clone());
        assert_eq!(recovered.steps[0].state, State::Abandoned);
        store
            .transition("payment", "success", Some(&fingerprint(&run.steps[0].task)))
            .unwrap();
        assert_eq!(runner(&root, plan).steps[0].state, State::Passed);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn cannot_retry_ancestor_of_uncertain_external_effect() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"local","command":"exit 1","retryable":true},{"id":"payment","command":"true","needs":["local"],"on":"failure","effect":"payment"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.steps[0].state = State::Failed;
        run.steps[1].state = State::NeedsReconciliation;
        run.steps[1].started = true;
        assert!(run.retry("local").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn durable_marker_prevents_replay_and_restores_outcome_after_restart() {
        let root = temp();
        let settings = root.join("settings");
        let source = r#"{"tasks":[{"id":"send","command":"printf x >> tally","effect":"external-transmission"},{"id":"after","command":"printf reviewed > after","needs":["send"]}]}"#;
        let plan = Plan::parse(source).unwrap();
        let mut first = Runner::new_with_settings(&root, plan.clone(), Some(&settings)).unwrap();
        first.tick();
        let mut second = Runner::new_with_settings(&root, plan.clone(), Some(&settings)).unwrap();
        assert_eq!(second.steps[0].state, State::NeedsReconciliation);
        assert!(second.steps[0].recovered);
        second.tick();
        assert_eq!(second.steps[1].state, State::Pending);
        let until = Instant::now() + Duration::from_secs(5);
        while first.busy() {
            assert!(Instant::now() < until);
            first.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(fs::read_to_string(root.join("tally")).unwrap(), "x");
        first
            .reconcile("send", true, "Independent mock receipt checked")
            .unwrap();
        let mut third = Runner::new_with_settings(&root, plan.clone(), Some(&settings)).unwrap();
        assert_eq!(third.steps[0].state, State::Passed);
        third.tick();
        assert_eq!(third.steps[1].state, State::Paused);
        assert!(!root.join("after").exists());
        let ledger = EffectStore::at(&root, &settings).unwrap();
        let raw = fs::read_to_string(&ledger.file).unwrap();
        assert!(!raw.contains("printf"));
        assert!(raw.contains("success"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&ledger.file).unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(
                fs::metadata(ledger.file.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
        ledger.reset("send").unwrap();
        let fourth = Runner::new_with_settings(&root, plan, Some(&settings)).unwrap();
        assert_eq!(fourth.steps[0].state, State::Pending);
        assert_eq!(fs::read_to_string(root.join("tally")).unwrap(), "x");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn crash_between_marker_and_spawn_never_executes_fixture() {
        let root = temp();
        let settings = root.join("settings");
        let plan = Plan::parse(
            r#"{"tasks":[{"id":"send","command":"printf bad > marker","effect":"payment"}]}"#,
        )
        .unwrap();
        let store = EffectStore::at(&root, &settings).unwrap();
        store
            .claim(&plan.tasks[0], &workflow_fingerprint(&plan.tasks))
            .unwrap();
        let mut resumed = Runner::new_with_settings(&root, plan, Some(&settings)).unwrap();
        resumed.tick();
        assert_eq!(resumed.steps[0].state, State::NeedsReconciliation);
        assert!(!root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn another_workflow_cannot_inherit_or_replay_prior_external_result() {
        let root = temp();
        let settings = root.join("settings");
        let first = Plan::parse(r#"{"tasks":[{"id":"notify","command":"printf local","effect":"external-transmission"}]}"#).unwrap();
        let store = EffectStore::at(&root, &settings).unwrap();
        store
            .claim(&first.tasks[0], &workflow_fingerprint(&first.tasks))
            .unwrap();
        store.transition("notify", "success", None).unwrap();
        let second = Plan::parse(r#"{"tasks":[{"id":"notify","command":"printf local","effect":"external-transmission"},{"id":"other","command":"true"}]}"#).unwrap();
        assert!(Runner::new_with_settings(&root, second, Some(&settings)).is_err());
        assert!(
            store
                .claim(&first.tasks[0], &workflow_fingerprint(&first.tasks))
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reconciliation_adopts_outcome_recorded_elsewhere() {
        let root = temp();
        let plan =
            Plan::parse(r#"{"tasks":[{"id":"send","command":"true","effect":"deployment"}]}"#)
                .unwrap();
        let mut run = runner(&root, plan);
        let store = run.effects.as_ref().unwrap();
        store
            .claim(&run.steps[0].task, &run.workflow_fingerprint)
            .unwrap();
        run.steps[0].state = State::NeedsReconciliation;
        store.transition("send", "success", None).unwrap();
        assert!(
            run.reconcile("send", false, "Independent mock check says failure")
                .is_err()
        );
        assert_eq!(run.steps[0].state, State::Passed);
        assert!(run.needs_reconciliation().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn removing_effect_category_cannot_bypass_pending_marker() {
        let root = temp();
        let settings = root.join("settings");
        let marked = Plan::parse(
            r#"{"tasks":[{"id":"send","command":"printf bad > marker","effect":"payment"}]}"#,
        )
        .unwrap();
        let store = EffectStore::at(&root, &settings).unwrap();
        store
            .claim(&marked.tasks[0], &workflow_fingerprint(&marked.tasks))
            .unwrap();
        let downgraded =
            Plan::parse(r#"{"tasks":[{"id":"send","command":"printf bad > marker"}]}"#).unwrap();
        assert!(Runner::new_with_settings(&root, downgraded, Some(&settings)).is_err());
        assert!(!root.join("marker").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn abandoning_external_outcome_skips_transitive_dependents_in_one_tick() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"a","command":"true","effect":"payment"},{"id":"b","command":"true","needs":["a"]},{"id":"c","command":"true","needs":["b"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.effects
            .as_ref()
            .unwrap()
            .claim(&run.steps[0].task, &run.workflow_fingerprint)
            .unwrap();
        run.steps[0].state = State::NeedsReconciliation;
        run.abandon("a").unwrap();
        run.tick();
        assert_eq!(
            run.steps.iter().map(|step| step.state).collect::<Vec<_>>(),
            [State::Abandoned, State::Skipped, State::Skipped]
        );
        assert!(!run.busy());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn local_ancestor_cannot_roll_back_with_unknown_external_descendant() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"a","command":"true","rollback":"true"},{"id":"b","command":"true","needs":["a"],"effect":"payment"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.steps[0].state = State::Passed;
        run.steps[0].exit_code = Some(0);
        run.steps[0].completed_iterations = 1;
        run.steps[1].state = State::NeedsReconciliation;
        run.steps[1].started = true;
        assert!(run.rollback_preview("a").is_err());
        run.steps[1].started = false;
        assert!(run.rollback_preview("a").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reconciliation_evidence_counts_characters() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"a","command":"true","effect":"deployment"}]}"#)
            .unwrap();
        let mut run = runner(&root, plan);
        run.effects
            .as_ref()
            .unwrap()
            .claim(&run.steps[0].task, &run.workflow_fingerprint)
            .unwrap();
        run.steps[0].state = State::NeedsReconciliation;
        assert!(run.reconcile("a", true, "한글세글").is_err());
        assert!(run.reconcile("a", true, &"한".repeat(200)).is_ok());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn declared_repeat_is_bounded_and_dependents_wait_for_final_iteration() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"repeat","command":"printf x >> tally","repeat":3,"repeatable":true},{"id":"after","command":"test $(cat tally) = xxx","needs":["repeat"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let path = root.join("test.sqlite");
        run.activity = Some(activity::Activity::start(&root, path.clone()).unwrap());
        run.checkpoint();
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            run.steps.iter().map(|step| step.state).collect::<Vec<_>>(),
            [State::Passed, State::Passed]
        );
        assert_eq!(run.steps[0].completed_iterations, 3);
        assert_eq!(fs::read_to_string(root.join("tally")).unwrap(), "xxx");
        assert_eq!(run.steps[0].attempt, 3);
        let rows = crate::usage::Ledger::open(&path)
            .unwrap()
            .timeline(crate::usage::project_id(&root), None, 100)
            .unwrap();
        assert_eq!(
            rows.iter()
                .filter(|row| row.summary.contains("iteration passed"))
                .count(),
            2
        );
        assert!(rows.iter().any(|row| {
            row.summary
                .ends_with("step 1 · attempt 3 · passed · exit 0")
        }));
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn rollback_requires_exact_preview_and_blocks_completed_descendants() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"write","command":"printf original > marker","rollback":"printf rolled > marker"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        assert!(run.rollback_preview("write").is_err());
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.rollback_preview("write"), Ok("printf rolled > marker"));
        assert!(
            run.begin_rollback("write", "printf changed > marker")
                .is_err()
        );
        run.begin_rollback("write", "printf rolled > marker")
            .unwrap();
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.steps[0].state, State::RolledBack);
        assert_eq!(run.steps[0].attempt, 2);
        assert_eq!(fs::read_to_string(root.join("marker")).unwrap(), "rolled");
        assert!(run.rollback_preview("write").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn rollback_rejects_completed_descendant() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"base","command":"true","rollback":"true"},{"id":"child","command":"true","needs":["base"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        for step in &mut run.steps {
            step.state = State::Passed;
            step.exit_code = Some(0);
            step.completed_iterations = 1;
        }
        assert!(run.rollback_preview("base").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn rollback_rejects_cancelled_descendant_that_started() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"base","command":"true","rollback":"true"},{"id":"child","command":"sleep 5","needs":["base"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.steps[1].state != State::Running {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        run.cancel();
        assert_eq!(run.steps[1].state, State::Cancelled);
        assert!(run.rollback_preview("base").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn rollback_allows_cancelled_descendant_that_never_started() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"base","command":"true","rollback":"true"},{"id":"child","command":"true","needs":["base"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.steps[0].state = State::Passed;
        run.steps[0].exit_code = Some(0);
        run.steps[0].completed_iterations = 1;
        run.steps[1].state = State::Cancelled;
        assert_eq!(run.rollback_preview("base"), Ok("true"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn partially_repeated_task_cannot_retry() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"repeat","command":"true","repeat":3,"repeatable":true,"retryable":true}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.steps[0].state = State::Failed;
        run.steps[0].completed_iterations = 1;
        assert!(run.retry("repeat").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn failed_rollback_cannot_be_replayed() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"write","command":"printf original > marker","rollback":"exit 9"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        run.begin_rollback("write", "exit 9").unwrap();
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.steps[0].state, State::RollbackFailed);
        assert_eq!(run.steps[0].exit_code, Some(9));
        assert!(run.begin_rollback("write", "exit 9").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn manual_and_breakpoint_pause_before_launch_then_resume() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"manual","command":"printf yes > manual-file","manual":true},{"id":"break","command":"printf yes > break-file","needs":["manual"],"breakpoint":true}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        assert_eq!(run.paused(), [("manual", "manual step")]);
        assert!(!run.busy());
        assert!(!root.join("manual-file").exists());
        run.resume("manual").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() || run.paused().is_empty() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(run.paused(), [("break", "breakpoint")]);
        assert!(root.join("manual-file").exists());
        assert!(!root.join("break-file").exists());
        run.resume("break").unwrap();
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(root.join("break-file").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn cancelling_paused_step_never_launches_it() {
        let root = temp();
        let plan = Plan::parse(
            r#"{"tasks":[{"id":"manual","command":"printf bad > bad-file","manual":true}]}"#,
        )
        .unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        run.cancel();
        assert!(run.resume("manual").is_err());
        run.tick();
        assert!(!root.join("bad-file").exists());
        assert_eq!(run.steps[0].state, State::Cancelled);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn always_and_failure_wait_for_paused_predecessor() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"gate","command":"exit 1","manual":true},{"id":"always","command":"true","needs":["gate"],"on":"always"},{"id":"failure","command":"true","needs":["gate"],"on":"failure"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        run.tick();
        assert_eq!(
            run.steps.iter().map(|step| step.state).collect::<Vec<_>>(),
            [State::Paused, State::Pending, State::Pending]
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn retry_failure_handler_uses_failed_predecessor_and_blocks_finished_descendant() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"base","command":"exit 1","retryable":true},{"id":"handler","command":"exit 3","needs":["base"],"on":"failure","retryable":true}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.steps[0].state = State::Failed;
        run.steps[1].state = State::Failed;
        assert!(run.retry("base").is_err());
        assert!(run.retry("handler").is_ok());
        assert_eq!(run.steps[1].state, State::Pending);
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn conditions_use_predecessor_exit_and_cancel_never_starts_next() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"bad","command":"exit 7"},{"id":"success","command":"echo wrong > success","needs":["bad"]},{"id":"failure","command":"echo expected > failure","needs":["bad"],"on":"failure"},{"id":"always","command":"echo expected > always","needs":["bad"],"on":"always"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            run.steps.iter().map(|s| s.state).collect::<Vec<_>>(),
            [State::Failed, State::Skipped, State::Passed, State::Passed]
        );
        assert!(!root.join("success").exists());
        assert!(root.join("failure").exists());
        assert!(root.join("always").exists());
        let plan =
            Plan::parse(r#"{"tasks":[{"id":"late","command":"echo wrong > late"}]}"#).unwrap();
        let mut cancelled = runner(&root, plan);
        cancelled.cancel();
        cancelled.tick();
        assert!(!root.join("late").exists());
        assert_eq!(cancelled.steps[0].state, State::Cancelled);
        assert!(run.retry("bad").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn node_edit_keeps_unknown_numeric_literals() {
        let input = r#"{"budget":12345678901234567890123,"ratio":0.12345678901234567890123,"tasks":[{"id":"a","command":"true","opaque":987654321098765432109876}]}"#;
        let edited = edit_node(
            input,
            "a",
            Task {
                id: "a".into(),
                command: "echo safe".into(),
                needs: vec![],
                on: Condition::Success,
                retryable: false,
                manual: false,
                breakpoint: false,
                repeat: 1,
                repeatable: false,
                rollback: None,
                effect: Effect::Local,
            },
        )
        .unwrap();
        assert!(edited.contains("12345678901234567890123"), "{edited}");
        assert!(edited.contains("0.12345678901234567890123"), "{edited}");
        assert!(edited.contains("987654321098765432109876"), "{edited}");
    }
    #[test]
    fn node_edits_preserve_unknown_fields_and_sync_dependencies() {
        let source = r#"{"display":"mine","tasks":[{"id":"first","command":"echo 1","extras":{"color":"mint"}},{"id":"later","command":"echo 2","needs":["first"],"priority":4}]}"#;
        let changed = edit_node(
            source,
            "first",
            Task {
                id: "renamed".into(),
                command: "echo changed".into(),
                needs: vec![],
                on: Condition::Success,
                retryable: false,
                manual: false,
                breakpoint: false,
                repeat: 1,
                repeatable: false,
                rollback: None,
                effect: Effect::Local,
            },
        )
        .unwrap();
        let json: Value = serde_json::from_str(&changed).unwrap();
        assert_eq!(json["display"], "mine");
        assert_eq!(json["tasks"][0]["extras"]["color"], "mint");
        assert_eq!(json["tasks"][1]["priority"], 4);
        assert_eq!(json["tasks"][1]["needs"], json!(["renamed"]));
        let removed = remove_node(&changed, "renamed").unwrap();
        let json: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(json["tasks"][0]["needs"], json!([]));
        assert_eq!(json["tasks"][0]["priority"], 4);
        let empty = remove_node(&removed, "later").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&empty).unwrap()["tasks"],
            json!([])
        );
        assert!(editor_nodes(&empty).unwrap().is_empty());
        let added = add_node(
            &empty,
            Task {
                id: "new".into(),
                command: "echo new".into(),
                needs: vec![],
                on: Condition::Success,
                retryable: false,
                manual: false,
                breakpoint: false,
                repeat: 1,
                repeatable: false,
                rollback: None,
                effect: Effect::Local,
            },
        )
        .unwrap();
        assert_eq!(Plan::parse(&added).unwrap().tasks[0].id, "new");
        assert!(
            add_node(
                &added,
                Task {
                    id: "new".into(),
                    command: "echo bad".into(),
                    needs: vec![],
                    on: Condition::Success,
                    retryable: false,
                    manual: false,
                    breakpoint: false,
                    repeat: 1,
                    repeatable: false,
                    rollback: None,
                    effect: Effect::Local
                }
            )
            .is_err()
        );
        assert!(
            edit_node(
                &added,
                "new",
                Task {
                    id: "new".into(),
                    command: "echo bad".into(),
                    needs: vec!["new".into()],
                    on: Condition::Success,
                    retryable: false,
                    manual: false,
                    breakpoint: false,
                    repeat: 1,
                    repeatable: false,
                    rollback: None,
                    effect: Effect::Local
                }
            )
            .is_err()
        );
    }
    #[test]
    fn templates_validate_and_preserve_existing_files() {
        let root = temp();
        let dir = root.join("settings");
        let document = r#"{"tasks":[{"id":"check","command":"echo safe"}]}"#;
        save_template(&dir, "my-check", document).unwrap();
        assert_eq!(load_template(&dir, "my-check").unwrap(), document);
        assert_eq!(list_templates(&dir).unwrap(), ["my-check"]);
        assert!(save_template(&dir, "my-check", document).is_err());
        assert!(save_template(&dir, "../escape", document).is_err());
        assert!(save_template(&dir, "invalid", r#"{"tasks":[]}"#).is_err());
        assert_eq!(load_template(&dir, "my-check").unwrap(), document);
        #[cfg(unix)]
        {
            let outside = root.join("outside.json");
            std::fs::write(&outside, document).unwrap();
            let link = dir.join("linked.json");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(load_template(&dir, "linked").is_err());
            assert_eq!(list_templates(&dir).unwrap(), ["my-check"]);
            let directory_link = root.join("linked-settings");
            std::os::unix::fs::symlink(&dir, &directory_link).unwrap();
            assert!(load_template(&directory_link, "my-check").is_err());
            assert!(list_templates(&directory_link).is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn runs_dependencies_and_skips_failures() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"first","command":"printf first"},{"id":"bad","command":"exit 7","retryable":true,"needs":["first"]},{"id":"never","command":"printf unwanted","needs":["bad"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            run.steps.iter().map(|s| s.state).collect::<Vec<_>>(),
            [State::Passed, State::Failed, State::Skipped]
        );
        assert!(run.steps[0].log.lines().iter().any(|l| l.contains("first")));
        assert!(
            run.steps[2]
                .log
                .lines()
                .iter()
                .all(|l| !l.contains("unwanted"))
        );
        assert_eq!(run.steps[1].exit_code, Some(7));
        assert!(run.retry("bad").is_ok());
        assert_eq!(
            (run.steps[1].state, run.steps[2].state),
            (State::Pending, State::Pending)
        );
        run.cancel();
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn explicit_start_and_retry_resume_skipped_dependents() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"last","command":"printf done > finished","needs":["middle"]},{"id":"middle","command":"printf ready","needs":["first"]},{"id":"first","command":"test -f ready","retryable":true}]}"#).unwrap();
        let mut run = runner(&root, plan);
        assert!(!root.join("finished").exists());
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            run.steps.iter().map(|s| s.state).collect::<Vec<_>>(),
            [State::Skipped, State::Skipped, State::Failed]
        );
        fs::write(root.join("ready"), "now").unwrap();
        run.retry("first").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(run.steps.iter().all(|s| s.state == State::Passed));
        assert_eq!(fs::read_to_string(root.join("finished")).unwrap(), "done");
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn cancelled_dependency_retries_with_its_descendants() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"a","command":"sleep 0.1; printf a","retryable":true},{"id":"b","command":"printf b","retryable":true,"needs":["a"]}]}"#).unwrap();
        let mut run = runner(&root, plan);
        run.tick();
        run.cancel();
        assert_eq!(
            run.steps.iter().map(|s| s.state).collect::<Vec<_>>(),
            [State::Cancelled, State::Cancelled]
        );
        assert!(run.retry("b").is_err());
        run.retry("a").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(run.steps.iter().all(|s| s.state == State::Passed));
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn short_lived_large_output_keeps_final_line() {
        let root = temp();
        let plan = Plan::parse(r#"{"tasks":[{"id":"many","command":"seq 1 20000"}]}"#).unwrap();
        let mut run = runner(&root, plan);
        let until = Instant::now() + Duration::from_secs(5);
        while run.busy() {
            assert!(Instant::now() < until);
            run.tick();
            // Drain small PTY buffers promptly so the producer can finish on hosted runners.
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(run.steps[0].state, State::Passed);
        assert!(run.steps[0].log.lines().iter().any(|line| line == "20000"));
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn bounded_parallel_and_cancel() {
        let root = temp();
        let tasks = (0..6)
            .map(|i| serde_json::json!({"id":format!("t{i}"),"command":"sleep 10"}))
            .collect::<Vec<_>>();
        let mut run = Runner::new(
            &root,
            Plan::parse(&serde_json::json!({"tasks":tasks}).to_string()).unwrap(),
        )
        .unwrap();
        run.tick();
        assert_eq!(
            run.steps
                .iter()
                .filter(|step| step.state == State::Running)
                .count(),
            MAX_RUNNING
        );
        run.cancel();
        assert!(run.steps.iter().all(|step| step.state == State::Cancelled));
        assert!(!run.busy());
        fs::remove_dir_all(root).unwrap();
    }
}
