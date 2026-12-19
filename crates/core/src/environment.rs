//! Environment inventory reads known local manifests and never stores secret values.
pub mod advisories;
pub mod locked;
pub mod managers;
pub mod pins;
pub use pins::{PinChange, apply_pin_change, preview_pin_change};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const LIMIT: u64 = 1024 * 1024;
const MAX_PACKAGES: usize = 1000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tool {
    pub name: &'static str,
    pub requested: Option<String>,
    pub installed: Option<String>,
    pub status: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Package {
    pub ecosystem: &'static str,
    pub name: String,
    pub requirement: String,
    pub license: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub root: PathBuf,
    pub tools: Vec<Tool>,
    pub packages: Vec<Package>,
    pub locks: Vec<Lockfile>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Lockfile {
    pub name: &'static str,
    pub bytes: u64,
    pub fingerprint: String,
}

#[derive(Clone, Debug)]
pub struct PinPreview {
    pub path: PathBuf,
    pub content: String,
    pub version: String,
    root: PathBuf,
    tool: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandPreview {
    pub ecosystem: &'static str,
    pub label: &'static str,
    pub command: &'static str,
}

#[derive(Clone, Debug)]
pub struct CommandReview {
    pub command: CommandPreview,
    pub impacts: Vec<String>,
    root: PathBuf,
    evidence: Vec<(String, Option<String>)>,
    locks: Vec<Lockfile>,
}

fn command_files(command: &CommandPreview) -> (&'static [&'static str], &'static [&'static str]) {
    match command.ecosystem {
        "Rust" => (&["Cargo.toml", "rust-toolchain.toml"], &["Cargo.lock"]),
        "Node.js" => (
            &["package.json", ".nvmrc", ".node-version", ".tool-versions"],
            &["package-lock.json", "pnpm-lock.yaml", "yarn.lock"],
        ),
        "Python" => (&["requirements.txt", ".python-version"], &[]),
        "Go" => (&["go.mod"], &["go.sum"]),
        _ => (&[], &[]),
    }
}

fn command_evidence(
    root: &Path,
    command: &CommandPreview,
) -> io::Result<Vec<(String, Option<String>)>> {
    command_files(command)
        .0
        .iter()
        .copied()
        .map(|name| Ok((name.to_owned(), manifest(root, name)?)))
        .collect()
}

fn command_locks(root: &Path, command: &CommandPreview) -> io::Result<Vec<Lockfile>> {
    let relevant = command_files(command).1;
    let locks = lockfiles(root)
        .into_iter()
        .filter(|lock| relevant.contains(&lock.name))
        .collect::<Vec<_>>();
    for name in relevant {
        match root.join(name).symlink_metadata() {
            Ok(meta)
                if !meta.is_file()
                    || meta.len() > 20 * LIMIT
                    || !locks
                        .iter()
                        .any(|lock| lock.name == *name && lock.fingerprint != "too-large") =>
            {
                return Err(io::Error::other(
                    "Lockfile cannot be verified before command",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(locks)
}

pub fn review_command(root: &Path, command: CommandPreview) -> io::Result<CommandReview> {
    let root = root.canonicalize()?;
    if !command_previews(&root).contains(&command) {
        return Err(io::Error::other(
            "Command is no longer available for this project",
        ));
    }
    let locks = command_locks(&root, &command)?;
    let impacts = match command.label {
        "Install" | "Fetch" => vec![
            "May download packages and change local dependency files".into(),
            "Package manager hooks or build scripts may run".into(),
        ],
        "Check" => vec!["Runs project code or build scripts".into()],
        "Outdated" | "Audit" => {
            vec!["May contact a package registry; results are not a local-only analysis".into()]
        }
        _ => vec!["Review command effects before running".into()],
    };
    let evidence = command_evidence(&root, &command)?;
    Ok(CommandReview {
        command,
        impacts,
        evidence,
        locks,
        root,
    })
}

impl CommandReview {
    pub fn confirm_launch(&self, root: &Path, script: &str) -> io::Result<()> {
        if root.canonicalize()? != self.root || script != self.command.command {
            return Err(io::Error::other(
                "Project or command changed. Review again.",
            ));
        }
        confirm_command(self).map(|_| ())
    }
}

pub fn confirm_command(review: &CommandReview) -> io::Result<&'static str> {
    if !command_previews(&review.root).contains(&review.command)
        || command_evidence(&review.root, &review.command)? != review.evidence
        || command_locks(&review.root, &review.command)? != review.locks
    {
        return Err(io::Error::other(
            "Dependency files changed. Review command again",
        ));
    }
    Ok(review.command.command)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyFinding {
    pub kind: &'static str,
    pub name: String,
    pub detail: String,
}

fn local_source_text(root: &Path) -> Option<String> {
    let mut queue = vec![root.to_path_buf()];
    let mut text = String::new();
    let mut visited = 0usize;
    let mut files = 0usize;
    while let Some(folder) = queue.pop() {
        for entry in fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            visited += 1;
            if visited > 2000 {
                return None;
            }
            let kind = entry.file_type().ok()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if !matches!(
                    entry.file_name().to_str(),
                    Some(
                        ".git"
                            | "node_modules"
                            | "target"
                            | ".venv"
                            | "venv"
                            | "dist"
                            | "build"
                            | "Library"
                            | ".next"
                    )
                ) {
                    queue.push(entry.path());
                }
            } else if kind.is_file()
                && entry
                    .path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext,
                            "rs" | "js" | "jsx" | "ts" | "tsx" | "py" | "go" | "java"
                        )
                    })
            {
                let meta = entry.metadata().ok()?;
                if meta.len() > 256 * 1024 || text.len() as u64 + meta.len() > 4 * LIMIT {
                    return None;
                }
                text.push_str(&fs::read_to_string(entry.path()).ok()?);
                text.push('\n');
                files += 1;
            }
        }
    }
    (files > 0).then_some(text)
}

/// Conservative local hints. Absence of a text reference is not proof a package is unused.
pub fn analyze_dependencies(inventory: &Inventory) -> io::Result<Vec<DependencyFinding>> {
    let root = &inventory.root;
    let mut findings = Vec::new();
    let mut omitted = 0usize;
    let mut add = |findings: &mut Vec<DependencyFinding>, kind, name: String, detail: String| {
        if findings.len() < 199 {
            findings.push(DependencyFinding { kind, name, detail });
        } else {
            omitted += 1;
        }
    };
    if let Some(package) = manifest(root, "package.json")?
        && let Ok(data) = serde_json::from_str::<Value>(&package)
        && let (Some(normal), Some(dev)) = (
            data["dependencies"].as_object(),
            data["devDependencies"].as_object(),
        )
    {
        for (name, requirement) in normal {
            if let Some(other) = dev.get(name)
                && other != requirement
            {
                add(
                    &mut findings,
                    "conflict",
                    name.clone(),
                    "Different dependency and devDependency requirements".into(),
                );
            }
        }
    }
    let mut node_pin = |name| match manifest(root, name) {
        Ok(value) => value,
        Err(_) => {
            add(
                &mut findings,
                "unknown",
                name.into(),
                "Version pin unreadable or unsupported; compare manually".into(),
            );
            None
        }
    };
    let (nvm, node_version) = (node_pin(".nvmrc"), node_pin(".node-version"));
    if let (Some(a), Some(b)) = (nvm, node_version)
        && a.trim().trim_start_matches('v') != b.trim().trim_start_matches('v')
    {
        add(
            &mut findings,
            "conflict",
            "Node.js".into(),
            ".nvmrc and .node-version disagree".into(),
        );
    }
    if inventory
        .locks
        .iter()
        .filter(|lock| {
            matches!(
                lock.name,
                "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock"
            )
        })
        .count()
        > 1
    {
        add(
            &mut findings,
            "conflict",
            "Node.js".into(),
            "Multiple package manager lockfiles".into(),
        );
    }
    let npm_lock = root.join("package-lock.json");
    if let Ok(meta) = npm_lock.symlink_metadata() {
        if meta.is_file() && meta.len() <= 20 * LIMIT {
            if let Ok(file) = fs::File::open(&npm_lock) {
                if let Ok(data) = serde_json::from_reader::<_, Value>(file.take(20 * LIMIT + 1)) {
                    if data["packages"].as_object().is_some() {
                        for package in inventory.packages.iter().filter(|p| p.ecosystem == "npm") {
                            let pinned = &package.requirement;
                            if pinned.split('.').count() == 3
                                && pinned.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                            {
                                let key = format!("node_modules/{}", package.name);
                                if let Some(locked) = data["packages"][&key]["version"].as_str()
                                    && locked != pinned
                                {
                                    add(
                                        &mut findings,
                                        "compatibility",
                                        package.name.clone(),
                                        format!(
                                            "Exact requirement {pinned} differs from local lock {locked}; review update impact"
                                        ),
                                    );
                                }
                            }
                        }
                    } else {
                        add(
                            &mut findings,
                            "unknown",
                            "package-lock.json".into(),
                            "Older lock format was not compared with direct requirements".into(),
                        );
                    }
                } else {
                    add(
                        &mut findings,
                        "unknown",
                        "package-lock.json".into(),
                        "Lockfile could not be parsed for version comparison".into(),
                    );
                }
            }
        } else {
            add(
                &mut findings,
                "unknown",
                "package-lock.json".into(),
                "Lockfile unreadable or exceeds local analysis limit".into(),
            );
        }
    }
    for tool in &inventory.tools {
        if tool.requested.is_some() && matches!(tool.status, "different" | "missing" | "review") {
            add(
                &mut findings,
                "compatibility",
                tool.name.into(),
                format!(
                    "Requested {:?}, installed {:?}; status {}",
                    tool.requested, tool.installed, tool.status
                ),
            );
        }
    }
    match local_source_text(root) {
        Some(source) => {
            for package in &inventory.packages {
                let needle = if package.ecosystem == "cargo" {
                    package.name.replace('-', "_")
                } else {
                    package.name.clone()
                };
                if !source.contains(&needle) {
                    add(
                        &mut findings,
                        "possible-unused",
                        package.name.clone(),
                        format!(
                            "No direct text reference in bounded source scan; {} imports or build tooling may use a different name",
                            package.ecosystem
                        ),
                    );
                }
            }
        }
        None => add(
            &mut findings,
            "unknown",
            "Source scan".into(),
            "Incomplete, absent, or over size limit; unused candidates not assessed".into(),
        ),
    }
    for package in inventory
        .packages
        .iter()
        .filter(|package| package.license.is_none())
        .take(50)
    {
        add(&mut findings, "license-unknown", package.name.clone(), "No verified license in local direct-dependency metadata; review upstream before redistribution".into());
    }
    if omitted > 0 {
        findings.push(DependencyFinding {
            kind: "unknown",
            name: "Review limit".into(),
            detail: format!("{omitted} findings omitted"),
        });
    }
    Ok(findings)
}

fn manifest(root: &Path, name: &str) -> io::Result<Option<String>> {
    let file = root.join(name);
    let metadata = match file.symlink_metadata() {
        Ok(info) => info,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(io::Error::other(format!(
            "{name} must be a regular file under 1 MiB"
        )));
    }
    let mut text = String::new();
    fs::File::open(file)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::other(format!("{name} exceeds 1 MiB")));
    }
    Ok(Some(text))
}

fn regular_marker(root: &Path, name: &str) -> bool {
    root.join(name)
        .symlink_metadata()
        .is_ok_and(|info| info.is_file())
}

fn pin_version(value: &str, tool: &str) -> bool {
    if tool == "rustc" && matches!(value, "stable" | "beta" | "nightly") {
        return true;
    }
    let segments = value.split('.').collect::<Vec<_>>();
    let length_ok = if tool == "node" {
        (1..=3).contains(&segments.len())
    } else {
        (2..=3).contains(&segments.len())
    };
    !value.is_empty()
        && value.len() <= 40
        && length_ok
        && segments
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub fn preview_pin(root: &Path, tool: &str, version: &str) -> io::Result<PinPreview> {
    let plan = pin_candidate(root, tool, version)?;
    match plan.path.symlink_metadata() {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Version pin already exists",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(plan),
        Err(err) => Err(err),
    }
}

fn pin_candidate(root: &Path, tool: &str, version: &str) -> io::Result<PinPreview> {
    let root = root.canonicalize()?;
    if !root.is_dir() || !pin_version(version, tool) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a numeric version or a Rust release channel",
        ));
    }
    let (tool, name, content) = match tool {
        "rustc" => (
            "rustc",
            "rust-toolchain.toml",
            format!("[toolchain]\nchannel = \"{version}\"\n"),
        ),
        "node" => ("node", ".nvmrc", format!("{version}\n")),
        "python3" => ("python3", ".python-version", format!("{version}\n")),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "No version pin format for this tool",
            ));
        }
    };
    let path = root.join(name);
    let alternative = match tool {
        "rustc" => Some("rust-toolchain"),
        "node" => Some(".node-version"),
        _ => None,
    };
    if alternative.is_some_and(|name| root.join(name).symlink_metadata().is_ok()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Another version pin already exists",
        ));
    }
    let keys: &[&str] = match tool {
        "rustc" => &["rust"],
        "node" => &["nodejs", "node"],
        _ => &["python"],
    };
    for config in [
        "mise.toml",
        ".mise.toml",
        "mise.local.toml",
        ".mise.local.toml",
    ] {
        if let Some(contents) = manifest(&root, config)?
            && pins::mise_defines(&contents, keys)
        {
            return Err(io::Error::other(format!(
                "A conflicting tool version is defined in {config}"
            )));
        }
    }
    if let Some(tool_versions) = manifest(&root, ".tool-versions")?
        && tool_versions.lines().any(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|key| keys.contains(&key))
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Another version pin already exists",
        ));
    }
    Ok(PinPreview {
        path,
        content,
        root,
        tool,
        version: version.to_owned(),
    })
}

pub fn create_pin(preview: &PinPreview) -> io::Result<()> {
    let current = preview_pin(&preview.root, preview.tool, &preview.version)?;
    if current.path != preview.path || current.content != preview.content {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Version pin preview changed",
        ));
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&preview.path)?;
    let result = (|| {
        use std::io::Write as _;
        output.write_all(preview.content.as_bytes())?;
        output.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&preview.path);
    }
    result
}

pub fn command_previews(root: &Path) -> Vec<CommandPreview> {
    let mut rows = Vec::new();
    for (marker, ecosystem, commands) in [
        (
            "Cargo.toml",
            "Rust",
            [
                ("Fetch", "cargo fetch"),
                ("Check", "cargo check"),
                ("Outdated", "cargo outdated"),
                ("Audit", "cargo audit"),
            ],
        ),
        (
            "requirements.txt",
            "Python",
            [
                ("Install", "python3 -m pip install -r requirements.txt"),
                ("Check", "python3 -m pip check"),
                ("Outdated", "python3 -m pip list --outdated"),
                ("Audit", "pip-audit"),
            ],
        ),
        (
            "go.mod",
            "Go",
            [
                ("Install", "go mod download"),
                ("Check", "go test ./..."),
                ("Outdated", "go list -m -u all"),
                ("Audit", "govulncheck ./..."),
            ],
        ),
    ] {
        if regular_marker(root, marker) {
            rows.extend(commands.into_iter().map(|(label, command)| CommandPreview {
                ecosystem,
                label,
                command,
            }));
        }
    }
    if regular_marker(root, "package.json") {
        let locks = ["package-lock.json", "pnpm-lock.yaml", "yarn.lock"]
            .into_iter()
            .filter(|name| regular_marker(root, name))
            .collect::<Vec<_>>();
        let commands = match locks.as_slice() {
            ["package-lock.json"] => Some(["npm ci", "npm test", "npm outdated", "npm audit"]),
            ["pnpm-lock.yaml"] => Some([
                "pnpm install --frozen-lockfile",
                "pnpm test",
                "pnpm outdated",
                "pnpm audit",
            ]),
            ["yarn.lock"] => Some([
                "yarn install --frozen-lockfile",
                "yarn test",
                "yarn outdated",
                "yarn audit",
            ]),
            [] => Some(["npm install", "npm test", "npm outdated", "npm audit"]),
            _ => None,
        };
        if let Some(commands) = commands {
            rows.extend(
                ["Install", "Check", "Outdated", "Audit"]
                    .into_iter()
                    .zip(commands)
                    .map(|(label, command)| CommandPreview {
                        ecosystem: "Node.js",
                        label,
                        command,
                    }),
            );
        }
    }
    rows
}

fn lockfiles(root: &Path) -> Vec<Lockfile> {
    let mut result = Vec::new();
    for name in [
        "Cargo.lock",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "uv.lock",
        "poetry.lock",
        "Pipfile.lock",
        "go.sum",
        "gradle.lockfile",
        "Podfile.lock",
    ] {
        let file = root.join(name);
        let Ok(info) = file.symlink_metadata() else {
            continue;
        };
        if !info.is_file() {
            continue;
        }
        if info.len() > 20 * LIMIT {
            result.push(Lockfile {
                name,
                bytes: info.len(),
                fingerprint: "too-large".into(),
            });
            continue;
        }
        let Ok(mut input) = fs::File::open(file) else {
            continue;
        };
        let mut hash = 0xcbf29ce484222325u64;
        let mut buffer = [0u8; 8192];
        let mut ok = true;
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(size) => {
                    for byte in &buffer[..size] {
                        hash = (hash ^ *byte as u64).wrapping_mul(0x100000001b3)
                    }
                }
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            result.push(Lockfile {
                name,
                bytes: info.len(),
                fingerprint: format!("{hash:016x}"),
            });
        }
    }
    result
}

fn safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() < 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/' | b'@')
        })
}

fn safe_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() < 120
        && value.bytes().any(|byte| byte.is_ascii_digit())
        && matches!(
            value.as_bytes()[0],
            b'0'..=b'9' | b'v' | b'^' | b'~' | b'<' | b'>' | b'=' | b'*'
        )
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'.' | b'-'
                        | b'_'
                        | b'^'
                        | b'~'
                        | b'<'
                        | b'>'
                        | b'='
                        | b'*'
                        | b'+'
                        | b'|'
                        | b','
                        | b' '
                )
        })
        && !value.contains("://")
}

fn add_package(inventory: &mut Inventory, ecosystem: &'static str, name: &str, version: &str) {
    if inventory.packages.len() < MAX_PACKAGES && safe_name(name) && safe_version(version) {
        inventory.packages.push(Package {
            ecosystem,
            name: name.to_owned(),
            requirement: version.to_owned(),
            license: None,
        });
    }
}

fn package_json(inventory: &mut Inventory, text: &str) {
    let Ok(data) = serde_json::from_str::<Value>(text) else {
        inventory
            .notes
            .push("package.json could not be parsed".into());
        return;
    };
    for section in ["dependencies", "devDependencies"] {
        if let Some(packages) = data[section].as_object() {
            for (name, version) in packages {
                if let Some(version) = version.as_str() {
                    add_package(inventory, "npm", name, version);
                }
            }
        }
    }
    if let Some(engine) = data["engines"]["node"]
        .as_str()
        .filter(|value| safe_version(value))
    {
        requested(inventory, "node", engine);
    }
}

fn npm_lock_licenses(inventory: &mut Inventory, root: &Path) {
    let file = root.join("package-lock.json");
    let Ok(info) = file.symlink_metadata() else {
        return;
    };
    if !info.is_file() || info.len() > 20 * LIMIT {
        return;
    }
    let Ok(input) = fs::File::open(file) else {
        return;
    };
    let Ok(data) = serde_json::from_reader::<_, Value>(input.take(20 * LIMIT + 1)) else {
        return;
    };
    for package in inventory
        .packages
        .iter_mut()
        .filter(|package| package.ecosystem == "npm")
    {
        let key = format!("node_modules/{}", package.name);
        package.license = data["packages"][&key]["license"]
            .as_str()
            .filter(|license| {
                !license.is_empty()
                    && license.len() <= 120
                    && license.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b' ' | b'.' | b'-' | b'+' | b'(' | b')' | b'/')
                    })
            })
            .map(str::to_owned);
    }
}

fn cargo_toml(inventory: &mut Inventory, text: &str) {
    let mut dependencies = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            dependencies = matches!(line, "[dependencies]" | "[dev-dependencies]");
            continue;
        }
        if !dependencies || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let version = value
            .strip_prefix('"')
            .and_then(|part| part.split_once('"'))
            .map(|(version, _)| version)
            .or_else(|| {
                value
                    .strip_prefix('{')?
                    .split("version")
                    .nth(1)?
                    .split_once('"')
                    .map(|(_, part)| part.split('"').next().unwrap_or_default())
            });
        if let Some(version) = version {
            add_package(inventory, "cargo", name.trim(), version);
        }
    }
}

fn requirements(inventory: &mut Inventory, text: &str) {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('-') {
            continue;
        }
        if let Some((name, version)) = line.split_once("==") {
            let name = name
                .trim()
                .split_once('[')
                .map_or(name.trim(), |(base, _)| base);
            let version = version.split(';').next().unwrap_or_default().trim();
            add_package(inventory, "pip", name, version);
        }
    }
}

fn go_mod(inventory: &mut Inventory, text: &str) {
    let mut block = false;
    for line in text.lines() {
        let line = line.trim();
        if line == "require (" {
            block = true;
            continue;
        }
        if line == ")" {
            block = false;
            continue;
        }
        let requirement = if block {
            line
        } else {
            line.strip_prefix("require ").unwrap_or("")
        };
        let mut words = requirement.split_whitespace();
        if let (Some(name), Some(version)) = (words.next(), words.next()) {
            add_package(inventory, "go", name, version);
        }
    }
}

fn requested(inventory: &mut Inventory, tool: &'static str, version: &str) {
    if safe_version(version)
        && let Some(item) = inventory.tools.iter_mut().find(|item| item.name == tool)
        && item.requested.is_none()
    {
        item.requested = Some(version.to_string());
    }
}

fn version_file(inventory: &mut Inventory, root: &Path, name: &str, tool: &'static str) {
    match manifest(root, name) {
        Ok(Some(text)) => {
            if let Some(version) = text
                .lines()
                .find(|line| !line.trim().is_empty())
                .map(str::trim)
            {
                requested(inventory, tool, version);
            }
        }
        Ok(None) => {}
        Err(error) => inventory.notes.push(error.to_string()),
    }
}

fn version_word<'a>(tool: &str, word: &'a str) -> Option<&'a str> {
    let word = word.trim_matches('"');
    let version = match tool {
        "go" => word.strip_prefix("go").unwrap_or(word),
        _ => word.strip_prefix('v').unwrap_or(word),
    };
    (version.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && version.contains('.')
        && safe_version(version))
    .then_some(version)
}

fn tool_version(root: &Path, name: &str, args: &[&str]) -> Option<String> {
    let executable =
        find_tool(root, name, &std::env::var_os("PATH")?).or_else(|| system_java(name, root))?;
    tool_version_at(&executable, name, args)
}

pub(crate) fn find_tool(root: &Path, name: &str, search: &std::ffi::OsStr) -> Option<PathBuf> {
    let binary = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&binary))
        .find_map(|candidate| {
            let path = candidate.canonicalize().ok()?;
            if !path.is_file() || path.starts_with(root) || macos_stub(&path, name) {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if path.metadata().ok()?.permissions().mode() & 0o111 == 0 {
                    return None;
                }
            }
            Some(candidate)
        })
}

fn shim_version(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.exists())
        .is_some_and(|candidate| {
            let path = candidate.to_string_lossy();
            path.contains("/.cargo/bin/")
                || path.contains("/.pyenv/shims/")
                || path.contains("/.asdf/shims/")
                || path.contains("/mise/shims/")
                || path.contains("/.volta/bin/")
        })
}

fn system_java(name: &str, root: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if name == "java" {
        if let Some(home) = std::env::var_os("JAVA_HOME") {
            let candidate = PathBuf::from(home).join("bin/java");
            if candidate
                .canonicalize()
                .is_ok_and(|path| path.is_file() && !path.starts_with(root))
            {
                return Some(candidate);
            }
        }
        let mut homes = fs::read_dir("/Library/Java/JavaVirtualMachines")
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("Contents/Home/bin/java"))
            .filter(|candidate| {
                candidate
                    .canonicalize()
                    .is_ok_and(|path| path.is_file() && !path.starts_with(root))
            })
            .collect::<Vec<_>>();
        homes.sort();
        return (homes.len() == 1).then(|| homes.remove(0));
    }
    let _ = (name, root);
    None
}

fn macos_stub(candidate: &Path, name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        if candidate == Path::new("/usr/bin/java") {
            return true;
        }
        candidate == Path::new("/usr/bin").join(name)
            && !Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (candidate, name);
        false
    }
}

fn tool_version_at(executable: &Path, name: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(executable)
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let output = child.stdout.take()?;
    let error = child.stderr.take()?;
    let (send, receive) = mpsc::sync_channel(2);
    fn collect(pipe: impl Read + Send + 'static, send: mpsc::SyncSender<io::Result<Vec<u8>>>) {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let outcome = pipe.take(4096).read_to_end(&mut bytes).map(|_| bytes);
            let _ = send.send(outcome);
        });
    }
    collect(output, send.clone());
    collect(error, send.clone());
    drop(send);
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output_until = until.max(Instant::now() + Duration::from_millis(300));
    for _ in 0..2 {
        let output = receive
            .recv_timeout(output_until.saturating_duration_since(Instant::now()))
            .ok()?
            .ok()?;
        let text = String::from_utf8(output).ok()?;
        if let Some(version) = text
            .split_whitespace()
            .find_map(|word| version_word(name, word))
        {
            return Some(version.to_owned());
        }
    }
    None
}

fn compare(requested: &str, installed: Option<&str>) -> &'static str {
    let Some(installed) = installed else {
        return "missing";
    };
    let exact = requested.trim_start_matches('v');
    if exact == installed || installed.starts_with(&format!("{exact}.")) {
        "match"
    } else if exact
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        "different"
    } else {
        "review"
    }
}

pub fn scan(root: &Path) -> io::Result<Inventory> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::other("Workspace must be a directory"));
    }
    let mut inventory = Inventory {
        root: root.clone(),
        ..Inventory::default()
    };
    for name in ["rustc", "node", "python3", "go", "java", "git"] {
        inventory.tools.push(Tool {
            name,
            requested: None,
            installed: None,
            status: "unknown",
        });
    }
    version_file(&mut inventory, &root, ".nvmrc", "node");
    version_file(&mut inventory, &root, ".node-version", "node");
    version_file(&mut inventory, &root, ".python-version", "python3");
    if let Some(text) = manifest(&root, "rust-toolchain.toml")?
        && let Some(line) = text
            .lines()
            .find(|line| line.trim_start().starts_with("channel"))
        && let Some(value) = line
            .split_once('=')
            .and_then(|(_, value)| value.trim().trim_matches('"').split_whitespace().next())
    {
        requested(&mut inventory, "rustc", value);
    }
    if let Some(text) = manifest(&root, "package.json")? {
        package_json(&mut inventory, &text)
    }
    if let Some(text) = manifest(&root, "Cargo.toml")? {
        cargo_toml(&mut inventory, &text)
    }
    if let Some(text) = manifest(&root, "requirements.txt")? {
        requirements(&mut inventory, &text)
    }
    if let Some(text) = manifest(&root, "go.mod")? {
        go_mod(&mut inventory, &text)
    }
    if ["package-lock.json", "pnpm-lock.yaml", "yarn.lock"]
        .into_iter()
        .filter(|name| regular_marker(&root, name))
        .count()
        > 1
    {
        inventory
            .notes
            .push("Multiple Node lockfiles found. Choose a package manager manually.".into());
    }
    inventory.locks = lockfiles(&root);
    npm_lock_licenses(&mut inventory, &root);
    inventory
        .packages
        .sort_by(|a, b| (a.ecosystem, &a.name).cmp(&(b.ecosystem, &b.name)));
    for tool in &mut inventory.tools {
        let arguments = if tool.name == "go" {
            vec!["version"]
        } else {
            vec!["--version"]
        };
        tool.installed = tool_version(&root, tool.name, &arguments);
        tool.status = tool
            .requested
            .as_deref()
            .map(|want| {
                if shim_version(tool.name) {
                    "review"
                } else {
                    compare(want, tool.installed.as_deref())
                }
            })
            .unwrap_or(if tool.installed.is_some() {
                "installed"
            } else {
                "missing"
            });
        #[cfg(target_os = "macos")]
        if tool.name == "java"
            && tool.installed.is_none()
            && std::env::var_os("JAVA_HOME").is_none()
            && fs::read_dir("/Library/Java/JavaVirtualMachines")
                .is_ok_and(|entries| entries.filter_map(Result::ok).count() > 1)
        {
            tool.status = "review";
            inventory.notes.push(
                "Multiple JDKs found. Choose JAVA_HOME to verify the active Java version.".into(),
            );
        }
    }
    Ok(inventory)
}

impl Inventory {
    pub fn snapshot(&self) -> Value {
        json!({
            "schema": 1,
            "platform": {"os":std::env::consts::OS,"architecture":std::env::consts::ARCH},
            "tools": self.tools.iter().map(|tool| json!({"name":tool.name,"requested":tool.requested,"installed":tool.installed,"status":tool.status})).collect::<Vec<_>>(),
            "packages": self.packages.iter().map(|package| json!({"ecosystem":package.ecosystem,"name":package.name,"requirement":package.requirement,"license":package.license})).collect::<Vec<_>>(),
            "locks": self.locks.iter().map(|lock| json!({"name":lock.name,"bytes":lock.bytes,"fingerprint":lock.fingerprint})).collect::<Vec<_>>(),
        })
    }
}

pub fn save_snapshot(file: &Path, snapshot: &Value) -> io::Result<()> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("No snapshot directory"))?;
    fs::create_dir_all(parent)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temp = file.with_extension(format!("{}-{stamp}.tmp", std::process::id()));
    let out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        serde_json::to_writer_pretty(&out, snapshot)?;
        out.sync_all()?;
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn load_snapshot(file: &Path) -> io::Result<Option<Value>> {
    let metadata = match file.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(io::Error::other("Invalid snapshot file"));
    }
    Ok(Some(serde_json::from_reader(fs::File::open(file)?)?))
}

/// Save a new snapshot while retaining an unreadable previous file for recovery.
pub fn save_with_recovery(
    file: &Path,
    snapshot: &Value,
) -> io::Result<(Vec<String>, Option<PathBuf>)> {
    let (before, recovered) = match load_snapshot(file) {
        Ok(before) => (before, None),
        Err(error) => {
            if !file.symlink_metadata()?.is_file() {
                return Err(error);
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let backup =
                file.with_extension(format!("invalid-{}-{stamp}.json", std::process::id()));
            fs::hard_link(file, &backup)?;
            (None, Some(backup))
        }
    };
    save_snapshot(file, snapshot)?;
    Ok((
        before.map_or_else(Vec::new, |old| changes(&old, snapshot)),
        recovered,
    ))
}

/// Assess a saved environment without installing or running anything.
pub fn reproduction(saved: &Value, current: &Value) -> io::Result<Vec<String>> {
    if saved["schema"] != 1
        || current["schema"] != 1
        || !saved["tools"].is_array()
        || !saved["locks"].is_array()
        || !current["tools"].is_array()
        || !current["locks"].is_array()
    {
        return Err(io::Error::other("Unsupported environment snapshot"));
    }
    let mut report = Vec::new();
    let source_os = saved["platform"]["os"].as_str();
    let target_os = current["platform"]["os"].as_str();
    if let (Some(source_os), Some(target_os)) = (source_os, target_os) {
        if source_os != target_os
            || saved["platform"]["architecture"] != current["platform"]["architecture"]
        {
            report.push(format!(
                "Review · platform {} / {} → {} / {}. Native dependencies may differ",
                source_os,
                saved["platform"]["architecture"]
                    .as_str()
                    .unwrap_or("unknown"),
                target_os,
                current["platform"]["architecture"]
                    .as_str()
                    .unwrap_or("unknown")
            ));
        }
    } else {
        report.push("Unknown · source or current operating system missing".into());
    }
    for tool in saved["tools"].as_array().unwrap() {
        let Some(name) = tool["name"].as_str() else {
            report.push("Unknown · unnamed saved tool".into());
            continue;
        };
        let actual = current["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name);
        let requested = tool["requested"].as_str();
        let installed = tool["installed"].as_str();
        match actual {
            None => report.push(format!("Unknown · {name} was not scanned on this device")),
            Some(_) if requested.is_none() && installed.is_none() => {
                report.push(format!("Unknown · {name} has no saved version or pin"))
            }
            Some(found) if found["installed"].as_str().is_none() => {
                report.push(format!("Unavailable · {name} is missing on this device"))
            }
            Some(found) if requested.is_none() && installed != found["installed"].as_str() => {
                report.push(format!(
                    "Review · {name} installed version differs and no pin was saved"
                ))
            }
            Some(found) if requested.is_some() => {
                match compare(requested.unwrap(), found["installed"].as_str()) {
                    "different" if found["status"] != "review" => report.push(format!(
                        "Unavailable · {name} does not satisfy the saved version pin"
                    )),
                    "match" if found["status"] != "review" => {}
                    _ => report.push(format!(
                        "Review · {name} version or shim needs confirmation"
                    )),
                }
            }
            _ => {}
        }
    }
    for lock in saved["locks"].as_array().unwrap() {
        let Some(name) = lock["name"].as_str() else {
            report.push("Unknown · unnamed saved lockfile".into());
            continue;
        };
        match current["locks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
        {
            None => report.push(format!("Unavailable · {name} lockfile missing")),
            Some(found)
                if found["fingerprint"] == "too-large" || lock["fingerprint"] == "too-large" =>
            {
                report.push(format!(
                    "Review · {name} exceeds the lockfile inspection limit"
                ))
            }
            Some(found) if found["fingerprint"] != lock["fingerprint"] => {
                report.push(format!("Review · {name} lockfile changed"))
            }
            _ => {}
        }
    }
    if report.is_empty() {
        report.push("Ready for manual validation · inventory matches the saved snapshot".into());
    }
    Ok(report)
}

pub fn changes(before: &Value, after: &Value) -> Vec<String> {
    let mut old = BTreeMap::new();
    let mut new = BTreeMap::new();
    for (value, map) in [(before, &mut old), (after, &mut new)] {
        for category in ["tools", "packages", "locks"] {
            for item in value[category].as_array().into_iter().flatten() {
                let name = item["name"].as_str().unwrap_or_default();
                let key = format!(
                    "{category}/{}/{}",
                    item["ecosystem"].as_str().unwrap_or_default(),
                    name
                );
                map.insert(
                    key,
                    if category == "tools" {
                        item["installed"].as_str().unwrap_or("missing").to_owned()
                    } else if category == "locks" {
                        item["fingerprint"].as_str().unwrap_or_default().to_owned()
                    } else {
                        format!(
                            "{} {}",
                            item["requirement"].as_str().unwrap_or_default(),
                            item["license"].as_str().unwrap_or("unknown license")
                        )
                    },
                );
            }
        }
    }
    new.iter()
        .filter(|(key, value)| old.get(*key) != Some(*value))
        .map(|(key, value)| {
            format!(
                "{key}  {} → {value}",
                old.get(key).map(String::as_str).unwrap_or("new")
            )
        })
        .chain(
            old.keys()
                .filter(|key| !new.contains_key(*key))
                .map(|key| format!("{key}  removed")),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewed_version_pin_never_overwrites_existing_content() {
        let root = std::env::temp_dir().join(format!("kitweft-pin-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let preview = preview_pin(&root, "rustc", "1.100.1").unwrap();
        assert!(preview.content.contains("1.100.1"));
        assert!(!preview.path.exists());
        assert!(preview_pin(&root, "rustc", "1.80").is_ok());
        create_pin(&preview).unwrap();
        assert!(create_pin(&preview).is_err());
        assert_eq!(fs::read_to_string(&preview.path).unwrap(), preview.content);
        assert!(preview_pin(&root, "node", "1.2.3; touch bad").is_err());
        assert!(preview_pin(&root, "rustc", "1.2.3.4").is_err());
        assert!(preview_pin(&root, "rustc", "1").is_err());
        assert!(preview_pin(&root, "unknown", "1.2.3").is_err());
        fs::write(root.join(".node-version"), "24").unwrap();
        assert!(preview_pin(&root, "node", "24.0").is_err());
        fs::write(root.join(".tool-versions"), "python 3.13.0\n").unwrap();
        assert!(preview_pin(&root, "python3", "3.12.0").is_err());
        fs::remove_file(root.join(".node-version")).unwrap();
        fs::write(root.join(".tool-versions"), "node 20.1.0\n").unwrap();
        assert!(preview_pin(&root, "node", "18.0.0").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn command_previews_are_static_and_lock_drift_is_detected() {
        let root = std::env::temp_dir().join(format!("kitweft-commands-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"install":"rm -rf everything"}}"#,
        )
        .unwrap();
        fs::write(root.join("package-lock.json"), "first").unwrap();
        let commands = command_previews(&root);
        assert_eq!(commands.len(), 4);
        assert_eq!(commands[0].command, "npm ci");
        assert!(
            commands
                .iter()
                .all(|item| !item.command.contains("everything"))
        );
        let first = scan(&root).unwrap().snapshot();
        assert!(!first.to_string().contains("first"));
        fs::write(root.join("package-lock.json"), "second").unwrap();
        let second = scan(&root).unwrap().snapshot();
        assert!(
            changes(&first, &second)
                .iter()
                .any(|item| item.contains("package-lock.json"))
        );
        fs::write(root.join("pnpm-lock.yaml"), "pnpm").unwrap();
        assert!(command_previews(&root).is_empty());
        assert!(
            scan(&root)
                .unwrap()
                .notes
                .iter()
                .any(|note| note.contains("Multiple Node lockfiles"))
        );
        fs::remove_file(root.join("package-lock.json")).unwrap();
        assert_eq!(
            command_previews(&root)[0].command,
            "pnpm install --frozen-lockfile"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn npm_license_is_only_reported_from_explicit_lock_metadata() {
        let root = std::env::temp_dir().join(format!("kitweft-license-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"left-pad":"^1.0","unknown":"^2.0"}}"#,
        )
        .unwrap();
        fs::write(root.join("package-lock.json"), r#"{"packages":{"node_modules/left-pad":{"license":"MIT"},"node_modules/unknown":{"license":"https://secret.example"}}}"#).unwrap();
        let inventory = scan(&root).unwrap();
        assert_eq!(
            inventory
                .packages
                .iter()
                .find(|p| p.name == "left-pad")
                .unwrap()
                .license
                .as_deref(),
            Some("MIT")
        );
        assert_eq!(
            inventory
                .packages
                .iter()
                .find(|p| p.name == "unknown")
                .unwrap()
                .license,
            None
        );
        assert!(!inventory.snapshot().to_string().contains("secret.example"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn requirements_comments_extras_and_markers_are_normalized() {
        let mut inventory = Inventory::default();
        requirements(
            &mut inventory,
            "requests==2.32.3  # pin\nflask[async]==3.1.0; python_version>\"3.8\"\n",
        );
        assert_eq!(
            inventory
                .packages
                .iter()
                .map(|p| (p.name.as_str(), p.requirement.as_str()))
                .collect::<Vec<_>>(),
            [("requests", "2.32.3"), ("flask", "3.1.0")]
        );
    }

    #[test]
    fn inventory_redacts_script_and_credentials_and_reports_mismatch() {
        let root = std::env::temp_dir().join(format!("kitweft-environment-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("package.json"),r#"{"dependencies":{"safe":"^1.2.3","@vendor/secret":"https://user:pass@example.com/x"},"scripts":{"build":"secret-token"},"engines":{"node":"999.0"}}"#).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[dependencies]\nserde_json = \"1\"\n[package]\nname=\"ignored\"",
        )
        .unwrap();
        fs::write(
            root.join("requirements.txt"),
            "flask==3.1.0\n--extra-index-url=https://user:pass@example.com\n",
        )
        .unwrap();
        let inventory = scan(&root).unwrap();
        let encoded = inventory.snapshot().to_string();
        assert!(!encoded.contains("secret-token") && !encoded.contains("user:pass"));
        assert!(encoded.contains("flask") && encoded.contains("serde_json"));
        assert!(matches!(
            inventory
                .tools
                .iter()
                .find(|tool| tool.name == "node")
                .unwrap()
                .status,
            "different" | "missing" | "review"
        ));
        let file = root.join("snapshot.json");
        save_snapshot(&file, &inventory.snapshot()).unwrap();
        assert!(
            changes(
                &load_snapshot(&file).unwrap().unwrap(),
                &inventory.snapshot()
            )
            .is_empty()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_output_covers_common_tools() {
        assert_eq!(version_word("node", "v24.1.0"), Some("24.1.0"));
        assert_eq!(version_word("go", "go1.23.2"), Some("1.23.2"));
        assert_eq!(version_word("java", "\"21.0.1\""), Some("21.0.1"));
        assert_eq!(version_word("node", "https://secret.example/2.0"), None);
    }

    #[test]
    fn symlink_shim_and_corrupt_snapshot_recovery() {
        let root = std::env::temp_dir().join(format!("kitweft-env-shim-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("dispatcher");
        fs::write(
            &source,
            "#!/bin/sh\ncase \"${0##*/}\" in node) echo v3.2.1;; *) echo v9.9.9;; esac\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::{fs::PermissionsExt, fs::symlink};
            fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
            let shim = root.join("node");
            symlink(&source, &shim).unwrap();
            assert_eq!(
                tool_version_at(&shim, "node", &["--version"]),
                Some("3.2.1".into())
            );
        }
        let file = root.join("snapshot.json");
        fs::write(&file, "{").unwrap();
        let current = json!({"schema":1,"tools":[],"packages":[]});
        let (changes, backup) = save_with_recovery(&file, &current).unwrap();
        assert!(changes.is_empty());
        assert_eq!(fs::read_to_string(backup.unwrap()).unwrap(), "{");
        assert_eq!(load_snapshot(&file).unwrap(), Some(current));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_unsafe_manifest_and_comparison_is_stable() {
        let root = std::env::temp_dir().join(format!("kitweft-env-unsafe-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/dev/null", root.join("package.json")).unwrap();
        #[cfg(unix)]
        assert!(scan(&root).is_err());
        fs::remove_dir_all(root).unwrap();
        let a = json!({"tools":[{"name":"rustc","installed":"1.1"}],"packages":[]});
        let b = json!({"tools":[{"name":"rustc","installed":"1.2"}],"packages":[{"ecosystem":"pip","name":"flask","requirement":"3"}]});
        assert_eq!(changes(&a, &b).len(), 2);
    }
}

#[cfg(test)]
mod reproduction_tests {
    use super::*;
    #[test]
    fn cross_platform_and_missing_inputs_are_explicit() {
        let saved = json!({"schema":1,"platform":{"os":"macos","architecture":"aarch64"},"tools":[{"name":"rustc","installed":"1.90","requested":"1.90"},{"name":"node","installed":null,"requested":null}],"locks":[{"name":"Cargo.lock","fingerprint":"a"}]});
        let current = json!({"schema":1,"platform":{"os":"linux","architecture":"x86_64"},"tools":[{"name":"rustc","installed":"1.80"}],"locks":[]});
        let report = reproduction(&saved, &current).unwrap().join("\n");
        assert!(report.contains("platform macos"));
        assert!(report.contains("rustc does not satisfy"));
        assert!(report.contains("node was not scanned"));
        assert!(report.contains("Cargo.lock lockfile missing"));
        let saved = json!({"schema":1,"platform":{"os":"linux","architecture":"x86_64"},"tools":[{"name":"node","requested":">=18","installed":"18.0"},{"name":"java","requested":null,"installed":null}],"locks":[{"name":"Cargo.lock","fingerprint":"a"}]});
        let current = json!({"schema":1,"platform":{"os":"linux","architecture":"x86_64"},"tools":[{"name":"node","installed":"24.1"},{"name":"java","installed":null}],"locks":[{"name":"Cargo.lock","fingerprint":"too-large"}]});
        let report = reproduction(&saved, &current).unwrap().join("\n");
        assert!(report.contains("Review · node"));
        assert!(report.contains("Unknown · java"));
        assert!(report.contains("Cargo.lock exceeds"));
        assert!(!report.contains("Unavailable"));
        assert!(reproduction(&json!({"schema":2}), &current).is_err());
    }
}

#[cfg(test)]
mod dependency_analysis_tests {
    use super::*;

    #[test]
    fn unrelated_pin_does_not_block_cargo_command_review() {
        let root =
            std::env::temp_dir().join(format!("kitweft-cargo-review-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", root.join(".nvmrc")).unwrap();
        let command = command_previews(&root)
            .into_iter()
            .find(|c| c.ecosystem == "Rust" && c.label == "Fetch")
            .unwrap();
        let review = review_command(&root, command).unwrap();
        assert_eq!(confirm_command(&review).unwrap(), "cargo fetch");
        #[cfg(unix)]
        {
            fs::write(root.join("missing"), "20\n").unwrap();
            assert_eq!(confirm_command(&review).unwrap(), "cargo fetch");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_findings_and_command_review_refuse_stale_manifests() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-deps-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"foo":"1.0.0","bar":"2.0.0"},"devDependencies":{"bar":"3.0.0"}}"#,
        )
        .unwrap();
        fs::write(root.join("main.js"), "import 'foo';").unwrap();
        fs::write(root.join("package-lock.json"), r#"{"packages":{"node_modules/foo":{"version":"1.0.0"},"node_modules/bar":{"version":"1.5.0"}}}"#).unwrap();
        fs::write(root.join(".nvmrc"), "18\n").unwrap();
        fs::write(root.join(".node-version"), "20\n").unwrap();
        let inventory = Inventory {
            root: root.canonicalize().unwrap(),
            packages: vec![
                Package {
                    ecosystem: "npm",
                    name: "foo".into(),
                    requirement: "1.0.0".into(),
                    license: Some("MIT".into()),
                },
                Package {
                    ecosystem: "npm",
                    name: "bar".into(),
                    requirement: "2.0.0".into(),
                    license: None,
                },
            ],
            tools: vec![Tool {
                name: "node",
                requested: Some("18".into()),
                installed: Some("20".into()),
                status: "different",
            }],
            ..Inventory::default()
        };
        let mut pinned = Inventory {
            tools: vec![Tool {
                name: "node",
                requested: Some("18".into()),
                installed: None,
                status: "unknown",
            }],
            ..Inventory::default()
        };
        package_json(&mut pinned, r#"{"engines":{"node":">=16"}}"#);
        assert_eq!(pinned.tools[0].requested.as_deref(), Some("18"));
        let findings = analyze_dependencies(&inventory).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "conflict" && f.name == "bar")
        );
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "conflict" && f.name == "Node.js")
        );
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "compatibility" && f.name == "node")
        );
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "compatibility" && f.name == "bar")
        );
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "possible-unused" && f.name == "bar")
        );
        assert!(
            !findings
                .iter()
                .any(|f| f.kind == "possible-unused" && f.name == "foo")
        );
        assert!(
            findings
                .iter()
                .any(|f| f.kind == "license-unknown" && f.name == "bar")
        );
        let command = command_previews(&root)
            .into_iter()
            .find(|c| c.label == "Install")
            .unwrap();
        let review = review_command(&root, command).unwrap();
        assert!(
            review
                .impacts
                .iter()
                .any(|impact| impact.contains("download"))
        );
        assert_eq!(confirm_command(&review).unwrap(), "npm ci");
        review.confirm_launch(&root, "npm ci").unwrap();
        assert!(review.confirm_launch(&root, "npm install").is_err());
        assert!(
            review
                .confirm_launch(root.parent().unwrap(), "npm ci")
                .is_err()
        );
        fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"foo":"2.0.0"}}"#,
        )
        .unwrap();
        assert!(confirm_command(&review).is_err());
        assert!(review.confirm_launch(&root, "npm ci").is_err());
        fs::write(root.join(".nvmrc"), "v20.1.0\n").unwrap();
        fs::write(root.join(".node-version"), "20.1.0\n").unwrap();
        assert!(
            !analyze_dependencies(&inventory)
                .unwrap()
                .iter()
                .any(|f| f.kind == "conflict" && f.name == "Node.js")
        );
        #[cfg(unix)]
        {
            fs::remove_file(root.join(".nvmrc")).unwrap();
            std::os::unix::fs::symlink(root.join(".node-version"), root.join(".nvmrc")).unwrap();
            assert!(
                analyze_dependencies(&inventory)
                    .unwrap()
                    .iter()
                    .any(|f| f.kind == "unknown" && f.name == ".nvmrc")
            );
            fs::remove_file(root.join(".nvmrc")).unwrap();
        }
        fs::write(
            root.join("package-lock.json"),
            r#"{"lockfileVersion":1,"dependencies":{"bar":{"version":"1.0.0"}}}"#,
        )
        .unwrap();
        assert!(
            analyze_dependencies(&inventory)
                .unwrap()
                .iter()
                .any(|f| f.kind == "unknown" && f.name == "package-lock.json")
        );
        let mut many = inventory.clone();
        for index in 0..250 {
            many.packages.push(Package {
                ecosystem: "npm",
                name: format!("missing-{index}"),
                requirement: "1.0.0".into(),
                license: None,
            });
        }
        assert!(
            analyze_dependencies(&many)
                .unwrap()
                .iter()
                .any(|f| f.name == "Review limit" && f.detail.contains("omitted"))
        );
        fs::remove_dir_all(root).unwrap();
    }
}
