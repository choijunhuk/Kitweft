//! Discover local tools and prepare literal process arguments. No repository file is executed while listing.
pub mod activity;
pub mod audit;
pub mod authoring;
mod docker;
pub mod figma;
pub mod market;
mod mcp;
mod pixels;
mod rea;
mod signature;
mod unity;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_CONFIG: u64 = 128 * 1024;
const MAX_TOOLS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Code,
    Godot,
    Blender,
    CraftAnything,
    Rea,
    Custom(Vec<String>),
    ProjectMcp(Vec<String>, Option<String>),
    ManualMcp(Vec<String>, Option<String>),
    Unity,
    Docker,
    Compose,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub executable: Option<PathBuf>,
    pub kind: Kind,
}

impl Tool {
    /// Local selection hint only. Launch always requires a freshly reviewed plan.
    pub fn selection_key(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let path = self.executable.as_ref()?;
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let mut hash = DefaultHasher::new();
        (
            &self.name,
            path,
            &self.kind,
            meta.len(),
            meta.modified().ok()?,
        )
            .hash(&mut hash);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino()).hash(&mut hash);
        }
        Some(hash.finish())
    }
}

pub fn saved_selection(tools: &[Tool], key: u64) -> Option<usize> {
    let mut hits = tools
        .iter()
        .enumerate()
        .filter(|(_, t)| t.selection_key() == Some(key));
    let (index, _) = hits.next()?;
    hits.next().is_none().then_some(index)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Discovery {
    None,
    Capabilities,
    Pixels,
    Mcp,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pixels: Option<pixels::Pair>,
    kind: Kind,
    executable_size: u64,
    executable_sha256: Option<String>,
    modified: SystemTime,
    #[cfg(unix)]
    inode: (u64, u64),
    pub name: String,
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub cwd: PathBuf,
    pub summary: String,
    rea_entry: Option<rea::Entry>,
    inspect: bool,
    discovery: Discovery,
}

#[derive(Debug)]
pub enum Outcome {
    Launched(u32),
    Report(String),
}

impl Plan {
    pub fn target_id(&self) -> i64 {
        crate::usage::project_id(&self.executable)
    }
    pub fn is_mcp_discovery(&self) -> bool {
        self.discovery == Discovery::Mcp
    }
    pub fn is_pixel_comparison(&self) -> bool {
        self.pixels.is_some()
    }
    pub fn is_discovery(&self) -> bool {
        self.discovery != Discovery::None
    }
    pub fn kind(&self) -> &Kind {
        &self.kind
    }
}

pub fn settings_file() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".kitweft/extensions.json"))
}

fn executable(path: &Path, workspace: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Executable path must be absolute",
        ));
    }
    let path = path.canonicalize()?;
    if path.starts_with(workspace) || !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Executable must be outside the workspace",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata()?.permissions().mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Executable lacks run permission",
            ));
        }
    }
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an .exe program",
        ));
    }
    Ok(path)
}

fn candidates(name: &str) -> Vec<PathBuf> {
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
    {
        paths.extend([
            PathBuf::from("/opt/homebrew/bin").join(name),
            PathBuf::from("/usr/local/bin").join(name),
        ]);
        match name {
            "cursor" => {
                paths.push("/Applications/Cursor.app/Contents/Resources/app/bin/cursor".into())
            }
            "codium" => {
                paths.push("/Applications/VSCodium.app/Contents/Resources/app/bin/codium".into())
            }
            "code" => paths.push(
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code".into(),
            ),
            "docker" => paths.push("/Applications/Docker.app/Contents/Resources/bin/docker".into()),
            "docker-compose" => paths.push(
                "/Applications/Docker.app/Contents/Resources/cli-plugins/docker-compose".into(),
            ),
            "godot" => paths.push("/Applications/Godot.app/Contents/MacOS/Godot".into()),
            "blender" => paths.push("/Applications/Blender.app/Contents/MacOS/Blender".into()),
            "craft-anything-cli" => paths
                .push("/Applications/Craft Anything.app/Contents/MacOS/craft-anything-cli".into()),
            _ => {}
        }
    }
    #[cfg(windows)]
    {
        if matches!(name, "docker.exe" | "docker-compose.exe")
            && let Some(home) = std::env::var_os("ProgramFiles")
        {
            paths.push(
                PathBuf::from(home)
                    .join("Docker/Docker/resources/bin")
                    .join(name),
            );
        }
        let editor = match name {
            "Code.exe" => Some("Microsoft VS Code/Code.exe"),
            "Cursor.exe" => Some("cursor/Cursor.exe"),
            "VSCodium.exe" => Some("VSCodium/VSCodium.exe"),
            _ => None,
        };
        if let Some(relative) = editor {
            if let Some(home) = std::env::var_os("LOCALAPPDATA") {
                paths.push(PathBuf::from(home).join("Programs").join(relative));
            }
            if let Some(folder) = std::env::var_os("ProgramFiles") {
                paths.push(PathBuf::from(folder).join(relative));
            }
        }
    }
    paths
}

pub(crate) fn installed_program(workspace: &Path, name: &str) -> io::Result<PathBuf> {
    candidates(name)
        .into_iter()
        .find_map(|path| executable(&path, workspace).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Install {name} outside the project"),
            )
        })
}

fn known(workspace: &Path) -> Vec<Tool> {
    let specs = [
        (
            "VS Code",
            if cfg!(windows) { "Code.exe" } else { "code" },
            Kind::Code,
        ),
        (
            "Godot",
            if cfg!(windows) { "godot.exe" } else { "godot" },
            Kind::Godot,
        ),
        (
            "Blender",
            if cfg!(windows) {
                "blender.exe"
            } else {
                "blender"
            },
            Kind::Blender,
        ),
        (
            "Craft Anything",
            if cfg!(windows) {
                "craft-anything-cli.exe"
            } else {
                "craft-anything-cli"
            },
            Kind::CraftAnything,
        ),
    ];
    let mut tools: Vec<_> = specs
        .into_iter()
        .map(|(name, binary, kind)| Tool {
            name: name.into(),
            executable: installed_program(workspace, binary).ok(),
            kind,
        })
        .collect();
    tools.push(Tool {
        name: "Unity Editor".into(),
        executable: unity::discover(workspace),
        kind: Kind::Unity,
    });
    for (name, command, kind) in [
        ("Docker CLI", "docker", Kind::Docker),
        ("Docker Compose", "docker-compose", Kind::Compose),
    ] {
        let binary = format!("{command}{}", std::env::consts::EXE_SUFFIX);
        tools.push(Tool {
            name: name.into(),
            executable: installed_program(workspace, &binary).ok(),
            kind,
        });
    }
    if rea::location().is_ok_and(|p| p.is_file()) {
        let node = if cfg!(windows) { "node.exe" } else { "node" };
        tools.push(Tool {
            name: "REA (MCP)".into(),
            kind: Kind::Rea,
            executable: candidates(node)
                .into_iter()
                .find_map(|path| check_mcp(workspace, &path, &[]).ok()),
        });
    }
    tools
}

fn reserved(name: &str) -> bool {
    [
        "VS Code",
        "Godot",
        "Blender",
        "Craft Anything",
        "REA (MCP)",
        "Docker CLI",
        "Docker Compose",
        "Unity Editor",
    ]
    .iter()
    .any(|s| s.eq_ignore_ascii_case(name))
}
fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.len() <= 80 && !name.chars().any(char::is_control)
}

fn reject_credentials(args: &[String]) -> io::Result<()> {
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        let key = lower
            .split(['=', ':', ' '])
            .next()
            .unwrap_or_default()
            .trim_start_matches('-')
            .replace('_', "-");
        if crate::memory::sensitive(arg)
            || [
                "token",
                "password",
                "secret",
                "api-key",
                "apikey",
                "authorization",
                "access-key",
                "private-key",
            ]
            .iter()
            .any(|name| key == *name || key.ends_with(&format!("-{name}")))
            || lower.split_once("://").is_some_and(|(_, rest)| {
                rest.split('/')
                    .next()
                    .is_some_and(|host| host.contains('@'))
            })
        {
            return Err(io::Error::other(
                "Remove credential arguments. Use private tool settings or OS secret storage.",
            ));
        }
    }
    Ok(())
}

fn valid_arguments(args: &[String]) -> bool {
    args.len() <= 12
        && args
            .iter()
            .all(|arg| arg.len() <= 256 && !arg.chars().any(char::is_control))
}

fn config_bytes(file: &Path) -> io::Result<Vec<u8>> {
    let meta = match file.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    if !meta.is_file() || meta.len() > MAX_CONFIG {
        return Err(io::Error::other("Invalid extensions settings file"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let input = options.open(file)?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::other("Invalid extensions settings file"));
    }
    let mut bytes = Vec::new();
    input.take(MAX_CONFIG + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CONFIG {
        return Err(io::Error::other("Invalid extensions settings size"));
    }
    Ok(bytes)
}
fn unique_settings(bytes: &[u8]) -> io::Result<Value> {
    fn keys(value: &Value) -> usize {
        match value {
            Value::Object(map) => map.len() + map.values().map(keys).sum::<usize>(),
            Value::Array(items) => items.iter().map(keys).sum(),
            _ => 0,
        }
    }
    let data: Value = serde_json::from_slice(bytes)?;
    // Valid JSON has one unquoted colon per key. Value silently collapses duplicates.
    let (mut quoted, mut escape, mut count) = (false, false, 0usize);
    for &byte in bytes {
        if escape {
            escape = false;
        } else {
            match byte {
                b'\\' => escape = true,
                b'"' => quoted = !quoted,
                b':' if !quoted => count += 1,
                _ => (),
            }
        }
    }
    if count != keys(&data) {
        return Err(io::Error::other(
            "Ambiguous or duplicate extension settings keys",
        ));
    }
    Ok(data)
}
fn config_value(bytes: &[u8]) -> io::Result<Value> {
    if bytes.is_empty() {
        Ok(json!({"version":1,"tools":[]}))
    } else {
        unique_settings(bytes)
    }
}
// Generic manifests cannot represent discovery-only permissions or executable pins.
fn ensure_general_tool(data: &Value, name: &str) -> io::Result<()> {
    if data["tools"].as_array().into_iter().flatten().any(|entry| {
        entry["name"]
            .as_str()
            .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
            && (entry.get("source").is_some() || entry.get("executableSha256").is_some())
    }) {
        return Err(io::Error::other(
            "MCP registration is protected. Review its digest or remove it explicitly.",
        ));
    }
    Ok(())
}

fn read_config(file: &Path) -> io::Result<Vec<(String, PathBuf, Vec<String>)>> {
    tools_in(&config_value(&config_bytes(file)?)?)
}
fn tools_in(data: &Value) -> io::Result<Vec<(String, PathBuf, Vec<String>)>> {
    if data["version"] != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported extensions settings version",
        ));
    }
    let items = data["tools"]
        .as_array()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Extensions list missing"))?;
    if items.len() > MAX_TOOLS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Too many extensions",
        ));
    }
    let mut tools = Vec::new();
    for item in items {
        let name = item["name"]
            .as_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Extension name missing"))?;
        let path = item["executable"].as_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Extension executable missing")
        })?;
        let args = item["arguments"]
            .as_array()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Extension arguments missing")
            })?
            .iter()
            .map(|part| {
                part.as_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Argument must be text")
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        if !valid_name(name)
            || !Path::new(path).is_absolute()
            || !valid_arguments(&args)
            || tools
                .iter()
                .any(|(previous, _, _): &(String, PathBuf, Vec<String>)| previous == name)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid extension entry",
            ));
        }
        tools.push((name.to_owned(), PathBuf::from(path), args));
    }
    Ok(tools)
}

fn write_config(file: &Path, previous: &[u8], data: &Value) -> io::Result<()> {
    tools_in(data)?;
    let bytes = serde_json::to_vec_pretty(data)?;
    if bytes.len() as u64 > MAX_CONFIG {
        return Err(io::Error::other("Extensions settings would exceed 128 KiB"));
    }
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Settings directory missing"))?;
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temp = parent.join(format!(".extensions-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&temp)?;
        output.write_all(&bytes)?;
        output.sync_all()?;
        drop(output);
        if config_bytes(file)? != previous {
            return Err(io::Error::other(
                "Extensions settings changed. Review again.",
            ));
        }
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn settings_lock(file: &Path) -> io::Result<fs::File> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Settings directory missing"))?;
    fs::create_dir_all(parent)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file.with_extension("lock"))?;
    crate::settings_lock(lock)
}

pub fn register(
    file: &Path,
    workspace: &Path,
    name: &str,
    program: &Path,
    args: &[String],
) -> io::Result<()> {
    register_tool(file, workspace, name, program, args, None)
}
fn register_tool(
    file: &Path,
    workspace: &Path,
    name: &str,
    program: &Path,
    args: &[String],
    pin: Option<(&str, &str)>,
) -> io::Result<()> {
    reject_credentials(args)?;
    let name = name.trim();
    if !valid_name(name) || !valid_arguments(args) || reserved(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid extension name or arguments",
        ));
    }
    let workspace = workspace.canonicalize()?;
    if program.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Executable path must be UTF-8",
        ));
    }
    executable(program, &workspace)?;
    let _lock = settings_lock(file)?;
    let previous = config_bytes(file)?;
    let mut data = config_value(&previous)?;
    let tools = tools_in(&data)?;
    if pin.is_none() {
        ensure_general_tool(&data, name)?;
    }
    if tools.iter().any(|(existing, _, _)| {
        existing == name || (pin.is_some() && existing.eq_ignore_ascii_case(name))
    }) || tools.len() == MAX_TOOLS
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Extension already registered or limit reached",
        ));
    }
    let mut entry = json!({"name":name,"executable":program,"arguments":args});
    if let Some((source, hash)) = pin {
        entry["executableSha256"] = json!(hash);
        entry["source"] = json!(source);
        entry["unsigned"] = json!(true);
    }
    data["tools"].as_array_mut().unwrap().push(entry);
    write_config(file, &previous, &data)
}

pub fn unregister(file: &Path, name: &str) -> io::Result<()> {
    let _lock = settings_lock(file)?;
    let previous = config_bytes(file)?;
    let mut data = config_value(&previous)?;
    tools_in(&data)?;
    let tools = data["tools"].as_array_mut().unwrap();
    let before = tools.len();
    tools.retain(|tool| tool["name"] != name);
    if tools.len() == before {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Extension not registered",
        ));
    }
    write_config(file, &previous, &data)
}

pub fn discover(workspace: &Path, file: &Path) -> io::Result<Vec<Tool>> {
    let workspace = workspace.canonicalize()?;
    let mut tools = known(&workspace);
    let data = config_value(&config_bytes(file)?)?;
    for (index, (name, program, arguments)) in tools_in(&data)?.into_iter().enumerate() {
        tools.push(Tool {
            name,
            executable: executable(&program, &workspace).ok(),
            kind: {
                let entry = &data["tools"][index];
                let digest = entry
                    .get("executableSha256")
                    .map(|v| v.as_str().unwrap_or_default().to_owned());
                match entry["source"].as_str() {
                    Some("project-mcp") => Kind::ProjectMcp(arguments, digest),
                    Some("manual-mcp") => Kind::ManualMcp(arguments, digest),
                    None if entry.get("source").is_none() && digest.is_none() => {
                        Kind::Custom(arguments)
                    }
                    _ => {
                        return Err(io::Error::other(
                            "Unsupported tool source or orphaned MCP digest",
                        ));
                    }
                }
            },
        });
    }
    Ok(tools)
}

pub fn prepare(workspace: &Path, tool: &Tool, input: &str) -> io::Result<Plan> {
    prepare_action(workspace, tool, input, Discovery::None)
}
pub fn prepare_capabilities(workspace: &Path, tool: &Tool) -> io::Result<Plan> {
    prepare_action(workspace, tool, "", Discovery::Capabilities)
}
fn is_launcher(resolved: &Path) -> bool {
    let name = resolved
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "npx"
            | "bunx"
            | "uvx"
    )
}
fn safe_mcp_args(args: &[String]) -> bool {
    valid_arguments(args)
        && reject_credentials(args).is_ok()
        && !args.iter().any(|arg| {
            let lower = arg.to_ascii_lowercase();
            arg.contains("{project}")
                || arg.contains("{input}")
                || crate::memory::sensitive(arg)
                || [
                    "token",
                    "password",
                    "secret",
                    "api-key",
                    "api_key",
                    "authorization",
                    "://",
                ]
                .iter()
                .any(|s| lower.contains(s))
                || matches!(
                    lower.as_str(),
                    "-e" | "-c" | "--eval" | "--allow-run" | "--deep"
                )
        })
}
/// Check the resolved program and static arguments without starting any process.
pub fn check_mcp(workspace: &Path, program: &Path, args: &[String]) -> io::Result<PathBuf> {
    let resolved = executable(program, &workspace.canonicalize()?)?;
    if is_launcher(&resolved) {
        return Err(io::Error::other(
            "Choose a preinstalled MCP server, not a shell or package runner",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if resolved.metadata()?.permissions().mode() & 0o002 != 0 {
            return Err(io::Error::other("World-writable MCP executable"));
        }
    }
    if !safe_mcp_args(args) {
        return Err(io::Error::other(
            "Use fixed local arguments without secrets, URLs, input substitutions or script evaluation",
        ));
    }
    Ok(resolved)
}

pub fn prepare_pixels(workspace: &Path, tool: &Tool, paths: [PathBuf; 2]) -> io::Result<Plan> {
    if tool.kind != Kind::CraftAnything {
        return Err(io::Error::other("Select Craft Anything"));
    }
    let mut plan = prepare_action(workspace, tool, "", Discovery::Pixels)?;
    let pair = pixels::Pair::review(&plan.cwd, paths)?;
    plan.summary.push_str(&format!("\n{}", pair.summary()));
    plan.pixels = Some(pair);
    Ok(plan)
}

pub fn prepare_mcp(workspace: &Path, tool: &Tool) -> io::Result<Plan> {
    if matches!(
        tool.kind,
        Kind::ProjectMcp(_, None) | Kind::ManualMcp(_, None)
    ) {
        return Err(io::Error::other("Review MCP digest before discovery"));
    }
    prepare_action(workspace, tool, "", Discovery::Mcp)
}
fn prepare_action(
    workspace: &Path,
    tool: &Tool,
    input: &str,
    discovery: Discovery,
) -> io::Result<Plan> {
    if tool.kind == Kind::Rea {
        if discovery != Discovery::Mcp {
            return Err(io::Error::other("REA supports MCP discovery only"));
        }
    } else if let (
        Discovery::Mcp,
        Kind::Custom(args) | Kind::ProjectMcp(args, _) | Kind::ManualMcp(args, _),
    ) = (discovery, &tool.kind)
    {
        check_mcp(
            workspace,
            tool.executable
                .as_deref()
                .ok_or_else(|| io::Error::other("Missing MCP executable"))?,
            args,
        )?;
    } else if discovery != Discovery::None
        && tool.kind != Kind::CraftAnything
        && !(discovery == Discovery::Capabilities
            && matches!(tool.kind, Kind::Docker | Kind::Compose))
    {
        return Err(io::Error::other(
            "Unsupported discovery method for this tool",
        ));
    }

    let workspace = workspace.canonicalize()?;
    let program = executable(
        tool.executable
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Tool is not installed"))?,
        &workspace,
    )?;
    if input.len() > 1024 || input.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Input must be one line under 1024 bytes",
        ));
    }
    let mut rea_entry = None;
    let (arguments, inspect) = match &tool.kind {
        Kind::Rea => {
            let entry = rea::entry(&workspace)?;
            let args = entry.arguments()?;
            rea_entry = Some(entry);
            (args, true)
        }
        Kind::Unity => (unity::arguments(&workspace, &program)?, false),
        Kind::Docker | Kind::Compose if discovery == Discovery::Capabilities => {
            (vec!["--help".into()], true)
        }
        Kind::Docker => (vec!["--version".into()], true),
        Kind::Compose => (vec!["version".into(), "--short".into()], true),
        Kind::Code => (
            vec!["--new-window".into(), workspace.display().to_string()],
            false,
        ),
        Kind::Godot => {
            if !workspace.join("project.godot").is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Select a Godot project",
                ));
            }
            (
                vec![
                    "--editor".into(),
                    "--path".into(),
                    workspace.display().to_string(),
                ],
                false,
            )
        }
        Kind::Blender => {
            let path = workspace.join(input).canonicalize()?;
            if !path.starts_with(&workspace)
                || !path.is_file()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("blend"))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Select a .blend file inside the workspace",
                ));
            }
            (vec![path.display().to_string()], false)
        }
        Kind::CraftAnything if discovery == Discovery::Pixels => (
            vec![
                "--clean-room".into(),
                "web-pixels-compare".into(),
                "--json".into(),
            ],
            true,
        ),
        Kind::CraftAnything if discovery == Discovery::Mcp => {
            (vec!["--clean-room".into(), "mcp".into()], true)
        }
        Kind::CraftAnything if discovery == Discovery::Capabilities => {
            (vec!["--clean-room".into(), "capabilities".into()], true)
        }
        Kind::CraftAnything => (vec!["doctor".into()], true),
        Kind::ProjectMcp(..) | Kind::ManualMcp(..) if discovery != Discovery::Mcp => {
            return Err(io::Error::other("MCP registrations support discovery only"));
        }
        Kind::ManualMcp(args, _) => (args.clone(), true),
        Kind::ProjectMcp(args, _) => {
            audit::check_direct(&program, args)?;
            (args.clone(), true)
        }
        Kind::Custom(args) if discovery == Discovery::Mcp => (args.clone(), true),
        Kind::Custom(template) => (
            template
                .iter()
                .map(|arg| substitute(arg, &workspace.display().to_string(), input))
                .collect(),
            false,
        ),
    };
    let summary = if tool.kind == Kind::Unity {
        format!(
            "Unity Editor {}\n{}\n{:?}",
            unity::version(&workspace)?,
            program.display().to_string().escape_debug(),
            arguments
        )
    } else if matches!(tool.kind, Kind::ProjectMcp(..)) {
        format!(
            "Project MCP · unsigned · discovery only\n{}\n{}\n{:?}",
            tool.name,
            program.display().to_string().escape_debug(),
            arguments
        )
    } else if discovery == Discovery::Mcp {
        format!(
            "{}\n{}\n{:?}",
            tool.name.escape_debug(),
            program.display().to_string().escape_debug(),
            arguments
        )
    } else {
        format!(
            "{}\n{}\n{}",
            tool.name,
            program.display(),
            arguments.join("\n")
        )
    };
    let executable_sha256 = matches!(discovery, Discovery::Mcp | Discovery::Pixels)
        .then(|| crate::updates::digest(&program))
        .transpose()?;
    if let Kind::ProjectMcp(_, Some(registered)) | Kind::ManualMcp(_, Some(registered)) = &tool.kind
        && executable_sha256.as_ref() != Some(registered)
    {
        return Err(io::Error::other(
            "MCP executable differs from registration. Verify the update before reviewing its new digest.",
        ));
    }
    let summary = if let Some(hash) = &executable_sha256 {
        format!("{summary}\nSHA-256  {hash}")
    } else {
        summary
    };
    let metadata = program.metadata()?;
    Ok(Plan {
        pixels: None,
        executable_sha256,
        rea_entry,
        discovery,
        kind: tool.kind.clone(),
        executable_size: metadata.len(),
        modified: metadata.modified()?,
        #[cfg(unix)]
        inode: {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        },
        name: tool.name.clone(),
        executable: program,
        arguments,
        cwd: workspace,
        summary,
        inspect,
    })
}

fn substitute(template: &str, project: &str, input: &str) -> String {
    let mut output = String::new();
    let mut remaining = template;
    while let Some(start) = remaining.find('{') {
        output.push_str(&remaining[..start]);
        remaining = &remaining[start..];
        if let Some(rest) = remaining.strip_prefix("{project}") {
            output.push_str(project);
            remaining = rest;
        } else if let Some(rest) = remaining.strip_prefix("{input}") {
            output.push_str(input);
            remaining = rest;
        } else {
            output.push('{');
            remaining = &remaining[1..];
        }
    }
    output.push_str(remaining);
    output
}

fn capture(
    mut stream: impl Read + Send + 'static,
    limit: u64,
) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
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

fn receive_before(
    receiver: mpsc::Receiver<io::Result<Vec<u8>>>,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| io::ErrorKind::TimedOut)?
}

#[cfg(unix)]
fn exited(child: &mut Child) -> io::Result<bool> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    // SAFETY: observe the owned child without reaping its process-group leader.
    if unsafe {
        libc::waitid(
            libc::P_PID,
            child.id(),
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(not(unix))]
fn exited(child: &mut Child) -> io::Result<bool> {
    Ok(child.try_wait()?.is_some())
}

fn stop_inspection(child: &mut Child) -> io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        // The group leader is still our unreaped child, so its PID cannot be reused.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = child.kill();
    child.wait()
}

fn revalidate(plan: &Plan, file: &Path, input: &str) -> io::Result<()> {
    let tools = discover(&plan.cwd, file)?;
    let tool = tools
        .iter()
        .find(|tool| tool.name == plan.name && tool.kind == plan.kind)
        .ok_or_else(|| io::Error::other("Tool registration changed. Refresh and preview again."))?;
    let current = if let Some(pair) = &plan.pixels {
        prepare_pixels(&plan.cwd, tool, pair.paths.clone())?
    } else {
        prepare_action(&plan.cwd, tool, input, plan.discovery)?
    };
    if &current != plan {
        return Err(io::Error::other(
            "Executable or arguments changed. Preview again.",
        ));
    }
    Ok(())
}

fn capability_report(bytes: &[u8]) -> io::Result<String> {
    let invalid = || io::Error::other("Unsupported Craft Anything capabilities response");
    if bytes.len() > 1024 * 1024 {
        return Err(invalid());
    }
    let data: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let version = data["version"]
        .as_str()
        .filter(|s| declared_version(s))
        .ok_or_else(invalid)?;
    let tools = data["tools"].as_u64().ok_or_else(invalid)?;
    let toolsets = data["toolsets"].as_array().ok_or_else(invalid)?.len();
    let engines = data["engines"].as_array().ok_or_else(invalid)?.len();
    Ok(format!(
        "Craft Anything {version} · {tools} tools · {toolsets} toolsets · {engines} engine entries"
    ))
}

pub fn execute(plan: Plan, file: &Path, input: &str) -> io::Result<Outcome> {
    let execution = activity::execute(plan, file, input, activity::Origin::Direct);
    if execution.receipt.is_none() {
        eprintln!("Local tool activity could not be recorded");
    }
    execution.result
}
fn launch(plan: Plan) -> io::Result<Outcome> {
    let mut command = Command::new(&plan.executable);
    command
        .args(&plan.arguments)
        .current_dir(&plan.cwd)
        .stdin(Stdio::null());
    if plan.pixels.is_some()
        || plan.discovery == Discovery::Mcp
        || matches!(plan.kind, Kind::Docker | Kind::Compose)
    {
        let temp = std::env::temp_dir().canonicalize()?;
        if temp.starts_with(&plan.cwd) {
            return Err(io::Error::other(
                "Inspection directory must be outside the workspace",
            ));
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let session = temp.join(format!("kitweft-mcp-{}-{stamp}", std::process::id()));
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&session)?;
        command
            .current_dir(&session)
            .env_clear()
            .env("HOME", &session)
            .env("USERPROFILE", &session)
            .env("TMPDIR", &session)
            .env("TMP", &session)
            .env("TEMP", &session);
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin");
        #[cfg(windows)]
        if let Some(system) = std::env::var_os("SystemRoot") {
            command
                .env("SystemRoot", &system)
                .env("PATH", Path::new(&system).join("System32"));
        }
        if let Some(pair) = &plan.pixels {
            let result = pair
                .stage(&session, &mut command)
                .and_then(|()| run_command(command, plan));
            fs::remove_dir_all(&session)?;
            return result;
        }
        let result = if plan.discovery == Discovery::Mcp {
            mcp::inspect(command)
        } else {
            command.env("DOCKER_CONFIG", &session);
            run_command(command, plan)
        };
        let _ = fs::remove_dir(&session);
        return result;
    }
    run_command(command, plan)
}

fn run_command(mut command: Command, plan: Plan) -> io::Result<Outcome> {
    if plan.inspect {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let out = capture(
            child.stdout.take().expect("piped stdout"),
            if plan.discovery == Discovery::Capabilities {
                1024 * 1024
            } else {
                65536
            },
        );
        let err = capture(child.stderr.take().expect("piped stderr"), 65536);
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            match exited(&mut child) {
                Ok(true) => break,
                Ok(false) if Instant::now() < limit => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                Ok(false) => {
                    let _ = stop_inspection(&mut child);
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(e) => {
                    let _ = stop_inspection(&mut child);
                    return Err(e);
                }
            }
        }
        let drain = limit.max(Instant::now() + Duration::from_millis(250));
        let outputs = receive_before(out, drain)
            .and_then(|output| receive_before(err, drain).map(|errors| (output, errors)));
        let status = stop_inspection(&mut child)?;
        let (output, errors) = outputs?;
        if matches!(plan.kind, Kind::Docker | Kind::Compose) {
            if !status.success() {
                return Err(io::Error::other("Docker metadata inspection failed"));
            }
            return docker::report(
                &plan.kind,
                plan.discovery == Discovery::Capabilities,
                &output,
            )
            .map(Outcome::Report);
        }
        if let Some(pair) = &plan.pixels {
            if !status.success() {
                return Err(io::Error::other("Craft Anything comparison failed"));
            }
            return pair.report(&output).map(Outcome::Report);
        }
        if plan.discovery == Discovery::Capabilities {
            if !status.success() {
                return Err(io::Error::other("Craft Anything capability check failed"));
            }
            return capability_report(&output).map(Outcome::Report);
        }
        if !status.success() {
            return Err(io::Error::other(format!(
                "{} failed with {status}: {}",
                plan.name,
                String::from_utf8_lossy(&errors)
                    .chars()
                    .take(300)
                    .collect::<String>()
            )));
        }
        return Ok(Outcome::Report(
            String::from_utf8_lossy(&output)
                .chars()
                .take(4000)
                .collect(),
        ));
    }
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child: Child = command.spawn()?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(Outcome::Launched(pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn signed_manifest_requires_trusted_publisher_and_unchanged_signature() {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os("KITWEFT_MARKET_CHILD").is_some() {
            let workspace = std::env::current_dir().unwrap();
            let settings = workspace.parent().unwrap().join("config/extensions.json");
            let found =
                market::browse("example/catalog", "SIGNEDtool", &settings, &workspace).unwrap();
            assert_eq!(found.entries.len(), 1);
            assert!(
                preview_import(&found.entries[0].manifest, &settings, &workspace)
                    .unwrap()
                    .signature_verified()
            );
            return;
        }
        let (root, settings, program) = fixture();
        let source = root.join("custom.json");
        let sig = root.join("custom.json.sig");
        let key = root.join("fixture");
        let trust = settings.with_file_name("extension-signers");
        fs::create_dir(settings.parent().unwrap()).unwrap();
        let mut data = json!({"schema":1,"name":"SignedTool","publisher":"test-author","version":"1","executable":program,"arguments":[],"unsigned":false});
        let bytes = serde_json::to_vec(&data).unwrap();
        fs::write(&source, &bytes).unwrap();
        assert!(preview_import(&source, &settings, &root).is_err());
        let ssh = |args: &[&str]| {
            let status = Command::new("/usr/bin/ssh-keygen")
                .current_dir(&root)
                .args(args)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                status.status.success(),
                "{}",
                String::from_utf8_lossy(&status.stderr)
            );
        };
        ssh(&[
            "-q", "-t", "ed25519", "-C", "fixture", "-N", "", "-f", "fixture",
        ]);
        ssh(&[
            "-Y",
            "sign",
            "-f",
            "fixture",
            "-n",
            "kitweft-extension-v1",
            "custom.json",
        ]);
        fs::remove_file(key).unwrap();
        let public = fs::read_to_string(root.join("fixture.pub")).unwrap();
        fs::write(&trust, format!("wrong-signer {public}")).unwrap();
        assert!(preview_import(&source, &settings, &root).is_err());
        fs::write(&trust, format!("test-author {public}")).unwrap();
        let bundle = |manifest: &Value| {
            json!({"schema":1,"entries":[{"manifest":manifest.to_string(),"signature":fs::read_to_string(&sig).unwrap()}]}).to_string()
        };
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("catalog.json"), bundle(&data)).unwrap();
        let gh = root.join("gh");
        fs::write(&gh,r#"#!/bin/sh
[ "$*" = "api --method GET repos/example/catalog/contents/kitweft-catalog.json -H Accept: application/vnd.github.raw+json" ] || exit 1
cat catalog.json
"#).unwrap();
        fs::set_permissions(gh, fs::Permissions::from_mode(0o700)).unwrap();
        let child=Command::new(std::env::current_exe().unwrap())
            .args(["--exact","extensions::tests::signed_manifest_requires_trusted_publisher_and_unchanged_signature"])
            .current_dir(&workspace).env("HOME",&root).env("KITWEFT_GH_MOCK_BIN",&root)
            .env("KITWEFT_MARKET_CHILD","1").output().unwrap();
        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{child:?}"
        );
        let search = |manifest: &Value, query: &str| {
            market::unpack(
                bundle(manifest).as_bytes(),
                "example/catalog",
                query,
                &settings,
                &root,
            )
        };
        assert!(search(&data, "other").unwrap().entries.is_empty());
        let catalog = search(&data, "SIGNEDtool").unwrap();
        assert_eq!(catalog.entries.len(), 1);
        let staged = catalog.entries[0].manifest.clone();
        assert!(
            preview_import(&staged, &settings, &root)
                .unwrap()
                .signature_verified()
        );
        assert!(catalog.entries[0].verified_at_search);
        let approved = preview_import(&staged, &settings, &root).unwrap();
        fs::write(&trust, format!("revoked {public}")).unwrap();
        assert!(preview_import(&staged, &settings, &root).is_err());
        assert!(apply_import(approved, &settings).is_err());
        assert!(!settings.exists());
        fs::write(&trust, format!("test-author {public}")).unwrap();
        drop(catalog);
        assert!(!staged.exists());
        let plan = preview_import(&source, &settings, &root).unwrap();
        assert!(plan.signature_verified());
        data["arguments"] = json!(["--changed"]);
        assert!(search(&data, "").is_err());
        fs::write(&source, data.to_string()).unwrap();
        assert!(preview_import(&source, &settings, &root).is_err());
        fs::write(&source, &bytes).unwrap();
        let signature = fs::read(&sig).unwrap();
        fs::write(&sig, b"forged").unwrap();
        assert!(apply_import(plan, &settings).is_err());
        assert!(!settings.exists());
        fs::write(&sig, signature).unwrap();
        apply_import(
            preview_import(&source, &settings, &root).unwrap(),
            &settings,
        )
        .unwrap();
        fs::remove_file(sig).unwrap();
        data["unsigned"] = json!(true);
        fs::write(source, data.to_string()).unwrap();
        assert!(preview_import(&root.join("custom.json"), &settings, &root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn manual_mcp_rechecks_before_registration_and_before_discovery() {
        use std::os::unix::fs::PermissionsExt;
        let (base, settings, _) = fixture();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let program = base.join("local-server");
        fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let review = || {
            audit::review_manual(
                &root,
                &settings,
                "Local",
                &program,
                &["--stdio".into(), "folder with spaces".into()],
            )
            .unwrap()
        };
        let load = || {
            discover(&root, &settings)
                .unwrap()
                .into_iter()
                .find(|t| t.name == "Local")
                .unwrap()
        };
        let first = review();
        assert!(first.description().contains("SHA-256"));
        fs::write(&program, "#!/bin/sh\nexit 2\n").unwrap();
        assert!(audit::register_reviewed(&root, &settings, first).is_err());
        audit::register_reviewed(&root, &settings, review()).unwrap();
        assert!(matches!(load().kind, Kind::ManualMcp(_, Some(_))));
        assert!(prepare(&root, &load(), "").is_err());
        let old = prepare_mcp(&root, &load()).unwrap();
        assert_eq!(old.arguments, ["--stdio", "folder with spaces"]);
        fs::write(&program, "#!/bin/sh\nexit 3\n").unwrap();
        assert!(prepare_mcp(&root, &load()).is_err());
        let update = audit::review_digest(&root, &settings, "Local").unwrap();
        assert!(update.is_update());
        audit::register_reviewed(&root, &settings, update).unwrap();
        assert_ne!(
            prepare_mcp(&root, &load()).unwrap().executable_sha256,
            old.executable_sha256
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn project_mcp_pin_survives_reload_and_does_not_follow_an_update() {
        use std::os::unix::fs::PermissionsExt;
        let (base, settings, _) = fixture();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let program = base.join("server");
        fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            root.join(".mcp.json"),
            serde_json::json!({"mcpServers":{"Example":{"command":program,"args":["--stdio"]}}})
                .to_string(),
        )
        .unwrap();
        let install = || {
            let review = audit::review_registration(&root, &settings, "Example").unwrap();
            audit::register_reviewed(&root, &settings, review).unwrap();
        };
        let load = || {
            discover(&root, &settings)
                .unwrap()
                .into_iter()
                .find(|t| t.name == "Example")
                .unwrap()
        };
        install();
        let before = load();
        let old = prepare_mcp(&root, &before).unwrap();
        assert!(
            matches!(&before.kind,Kind::ProjectMcp(_,Some(pin)) if Some(pin)==old.executable_sha256.as_ref())
        );
        let saved = fs::read(&settings).unwrap();
        fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(
            prepare_mcp(&root, &load())
                .unwrap_err()
                .to_string()
                .contains("differs from registration")
        );
        assert_eq!(fs::read(&settings).unwrap(), saved);
        let stale = audit::review_digest(&root, &settings, "Example").unwrap();
        assert!(
            stale.is_update()
                && stale
                    .description()
                    .contains(old.executable_sha256.as_deref().unwrap())
        );
        let mut newer = config_value(&saved).unwrap();
        newer["future"] = json!(42);
        fs::write(&settings, newer.to_string()).unwrap();
        assert!(audit::register_reviewed(&root, &settings, stale).is_err());
        let changed = audit::review_digest(&root, &settings, "Example").unwrap();
        fs::write(&program, "#!/bin/sh\nexit 2\n").unwrap();
        assert!(audit::register_reviewed(&root, &settings, changed).is_err());
        let updated = audit::review_digest(&root, &settings, "Example").unwrap();
        audit::register_reviewed(&root, &settings, updated).unwrap();
        assert_eq!(
            config_value(&fs::read(&settings).unwrap()).unwrap()["future"],
            42
        );
        assert!(audit::review_digest(&root, &settings, "Example").is_err());
        let new = prepare_mcp(&root, &load()).unwrap();
        assert_ne!(old.executable_sha256, new.executable_sha256);
        assert!(revalidate(&old, &settings, "").is_err());
        let mut data = config_value(&fs::read(&settings).unwrap()).unwrap();
        data["tools"][0]["executableSha256"] = Value::Null;
        fs::write(&settings, data.to_string()).unwrap();
        assert!(prepare_mcp(&root, &load()).is_err());
        data["tools"][0]
            .as_object_mut()
            .unwrap()
            .remove("executableSha256");
        fs::write(&settings, data.to_string()).unwrap();
        let legacy = load();
        assert!(matches!(legacy.kind, Kind::ProjectMcp(_, None)));
        assert!(prepare(&root, &legacy, "").is_err());
        assert!(prepare_mcp(&root, &legacy).is_err());
        let upgrade = audit::review_digest(&root, &settings, "Example").unwrap();
        audit::register_reviewed(&root, &settings, upgrade).unwrap();
        assert!(prepare_mcp(&root, &load()).is_ok());
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn mcp_rejects_rewritten_executable_even_with_matching_metadata() {
        use std::os::unix::fs::PermissionsExt;
        let (base, settings, _) = fixture();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let program = base.join("example-server");
        fs::write(&program, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        register(&settings, &root, "Example", &program, &["--stdio".into()]).unwrap();
        let tool = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|t| t.name == "Example")
            .unwrap();
        let project_settings = base.join("isolated/settings.json");
        fs::write(
            root.join(".mcp.json"),
            serde_json::json!({"mcpServers":{"Server":{"command":program,"args":["--stdio"]}}})
                .to_string(),
        )
        .unwrap();
        let registration = audit::review_registration(&root, &project_settings, "Server").unwrap();
        let original = prepare_mcp(&root, &tool).unwrap();
        revalidate(&original, &settings, "").unwrap();
        fs::write(&program, b"#!/bin/sh\nexit 1\n").unwrap();
        fs::File::options()
            .write(true)
            .open(&program)
            .unwrap()
            .set_modified(original.modified)
            .unwrap();
        let meta = program.metadata().unwrap();
        assert_eq!(meta.len(), original.executable_size);
        assert_eq!(meta.modified().unwrap(), original.modified);
        assert!(audit::register_reviewed(&root, &project_settings, registration).is_err());
        assert!(!project_settings.exists());
        assert!(revalidate(&original, &settings, "").is_err());
        let fresh = prepare_mcp(&root, &tool).unwrap();
        assert_ne!(original.executable_sha256, fresh.executable_sha256);
        assert!(
            fresh
                .summary
                .contains(fresh.executable_sha256.as_ref().unwrap())
        );
        revalidate(&fresh, &settings, "").unwrap();
        fs::remove_dir_all(base).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn custom_stdio_server_discovery_uses_disposable_directory() {
        use std::os::unix::fs::PermissionsExt;
        let (base, settings, _) = fixture();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let exe = base.join("local-server");
        fs::write(&exe,r#"#!/bin/sh
set -eu
[ "$PWD" = "$HOME" ] && [ "$TMPDIR" = "$HOME" ] || exit 1
[ "$1" = "--stdio" ] || exit 2
read -r first
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","serverInfo":{"version":"1.0"},"capabilities":{"tools":{}}}}'
read -r initialized
read -r list
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"fixture"}]}}'
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        register(&settings, &root, "Example", &exe, &["--stdio".into()]).unwrap();
        let tool = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|t| t.name == "Example")
            .unwrap();
        let plan = prepare_mcp(&root, &tool).unwrap();
        let db = crate::usage::Ledger::open(Path::new(":memory:")).unwrap();
        let Outcome::Report(text) =
            activity::execute_in(Some(&db), plan, &settings, "", activity::Origin::Direct)
                .result
                .unwrap()
        else {
            panic!("server should exit")
        };
        assert!(text.contains("1 advertised"));
        let log = activity::recent_in(&db, &root).unwrap();
        assert_eq!(log.len(), 1);
        assert!(log[0].contains("MCP discovery · report received"));
        assert!(
            !log[0].contains("Example")
                && !log[0].contains("--stdio")
                && !log[0].contains("fixture")
        );
        assert!(activity::recent_in(&db, &base).unwrap().is_empty());
        let mut changed = prepare_mcp(&root, &tool).unwrap();
        changed.arguments.push("private-input".into());
        assert!(
            activity::execute_in(
                Some(&db),
                changed,
                &settings,
                "",
                activity::Origin::Workflow
            )
            .result
            .is_err()
        );
        let log = activity::recent_in(&db, &root).unwrap();
        assert_eq!(log.len(), 2);
        assert!(
            log[0].contains("Workflow")
                && log[0].contains("blocked before launch")
                && !log[0].contains("private-input")
        );
        // A missing ledger or rejected INSERT must never silently permit execution.
        for origin in [activity::Origin::Direct, activity::Origin::Workflow] {
            let attempt = activity::execute_in(
                None,
                prepare_mcp(&root, &tool).unwrap(),
                &settings,
                "",
                origin,
            );
            assert!(
                attempt
                    .result
                    .unwrap_err()
                    .to_string()
                    .contains("before launch")
            );
            assert!(attempt.receipt.is_none());
        }
        for failure in ["RAISE(ABORT,'fixture')", "RAISE(IGNORE)"] {
            db.query(&format!("CREATE TRIGGER reject_approval BEFORE INSERT ON tool_activity BEGIN SELECT {failure}; END"),&[]).unwrap();
            let attempt = activity::execute_in(
                Some(&db),
                prepare_mcp(&root, &tool).unwrap(),
                &settings,
                "",
                activity::Origin::Direct,
            );
            assert!(
                attempt
                    .result
                    .unwrap_err()
                    .to_string()
                    .contains("before launch")
            );
            assert!(attempt.receipt.is_none());
            db.query("DROP TRIGGER reject_approval", &[]).unwrap();
            assert_eq!(activity::recent_in(&db, &root).unwrap().len(), 2);
        }
        db.query("CREATE TRIGGER fail_record BEFORE UPDATE ON tool_activity BEGIN SELECT RAISE(ABORT,'fixture'); END",&[]).unwrap();
        let execution = activity::execute_in(
            Some(&db),
            prepare_mcp(&root, &tool).unwrap(),
            &settings,
            "",
            activity::Origin::Direct,
        );
        assert!(matches!(execution.result, Ok(Outcome::Report(_))));
        assert!(execution.receipt.is_none());
        let log = activity::recent_in(&db, &root).unwrap();
        assert_eq!(log.len(), 3);
        assert!(log[0].contains("unconfirmed"));
        assert_eq!(root.read_dir().unwrap().count(), 0);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn custom_mcp_review_blocks_sensitive_args_and_preserves_literal_values() {
        let (root, settings, program) = fixture();
        let args = vec!["--stdio".into(), "two words".into()];
        for bad in [
            "{project}",
            "{input}",
            "--api-key",
            "--token=demo",
            "https://local.invalid",
            "--eval",
            "--allow-run",
        ] {
            assert!(check_mcp(&root, &program, &[bad.to_owned()]).is_err());
        }
        register(&settings, &root, "Local MCP", &program, &args).unwrap();
        let tool = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|t| t.name == "Local MCP")
            .unwrap();
        let plan = prepare_mcp(&root, &tool).unwrap();
        assert_eq!(plan.arguments, args);
        revalidate(&plan, &settings, "").unwrap();
        unregister(&settings, "Local MCP").unwrap();
        assert!(revalidate(&plan, &settings, "").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn capabilities_use_fixed_arguments_and_only_public_summary_fields() {
        let (root, _, program) = fixture();
        let tool = Tool {
            name: "Craft Anything".into(),
            kind: Kind::CraftAnything,
            executable: Some(program),
        };
        let plan = prepare_capabilities(&root, &tool).unwrap();
        assert_eq!(plan.arguments, ["--clean-room", "capabilities"]);
        assert!(plan.is_discovery());
        assert_eq!(prepare(&root, &tool, "").unwrap().arguments, ["doctor"]);
        let body = json!({"version":"0.3.0","host":"PRIVATE","tools":25,"toolsets":[{"path":"PRIVATE"}],"engines":[{},{}]});
        assert_eq!(
            capability_report(body.to_string().as_bytes()).unwrap(),
            "Craft Anything 0.3.0 · 25 tools · 1 toolsets · 2 engine entries"
        );
        assert!(capability_report(b"{}").is_err());
        assert!(capability_report(&vec![0; 1024 * 1024 + 1]).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn credential_arguments_are_not_persisted_imported_or_exported() {
        let (root, settings, program) = fixture();
        let args = vec!["--access-token".to_owned(), "example-value".into()];
        assert!(register(&settings, &root, "Test", &program, &args).is_err());
        assert!(!settings.exists());
        let source = root.join("adapter.json");
        let manifest = json!({"schema":1,"name":"Test","publisher":"Local","version":"1","executable":program,"arguments":args,"unsigned":true});
        fs::write(&source, manifest.to_string()).unwrap();
        assert!(preview_import(&source, &settings, &root).is_err());
        fs::create_dir(settings.parent().unwrap()).unwrap();
        fs::write(&settings,json!({"version":1,"tools":[{"name":"Test","publisher":"Local","declaredVersion":"1","executable":program,"arguments":args}]}).to_string()).unwrap();
        let export = root.join("export.json");
        assert!(export_manifest(&settings, "Test", &export).is_err());
        assert!(!export.exists());
        assert_eq!(audit::inspect(&root, &settings).len(), 1);
        unregister(&settings, "Test").unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn general_tools_cannot_replace_or_export_mcp_registrations() {
        let (root, settings, program) = fixture();
        let source = root.join("adapter.json");
        let export = root.join("export.json");
        let manifest = json!({"schema":1,"name":"Server","publisher":"Local","version":"1","executable":program,"arguments":["--stdio"],"unsigned":true});
        fs::write(&source, manifest.to_string()).unwrap();
        let old = preview_import(&source, &settings, &root).unwrap();
        fs::create_dir(settings.parent().unwrap()).unwrap();
        for origin in ["project-mcp", "manual-mcp"] {
            let data = json!({"version":1,"tools":[{"name":"Server","source":origin,"executable":program,"arguments":["--stdio"],"publisher":"Local","declaredVersion":"1"}]});
            let bytes = data.to_string();
            fs::write(&settings, &bytes).unwrap();
            assert!(preview_import(&source, &settings, &root).is_err());
            assert!(export_manifest(&settings, "Server", &export).is_err());
            assert!(!export.exists());
            assert!(register(&settings, &root, "server", &program, &[]).is_err());
            let mut alias = manifest.clone();
            alias["name"] = json!("server");
            fs::write(&source, alias.to_string()).unwrap();
            assert!(preview_import(&source, &settings, &root).is_err());
            fs::write(&source, manifest.to_string()).unwrap();
            assert_eq!(fs::read_to_string(&settings).unwrap(), bytes);
        }
        assert!(apply_import(old, &settings).is_err());
        let damaged = json!({"version":1,"tools":[{"name":"Server","executable":program,"arguments":[],"executableSha256":"abc"}]});
        fs::write(&settings, damaged.to_string()).unwrap();
        assert!(discover(&root, &settings).is_err());
        unregister(&settings, "Server").unwrap();
        assert!(preview_import(&source, &settings, &root).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn declarative_manifest_import_update_and_export_require_review() {
        let (root, settings, program) = fixture();
        let source = root.join("adapter.json");
        let exported = root.join("out.json");
        assert!(export_manifest(&settings, "LocalTool", Path::new("relative.json")).is_err());
        let manifest = json!({"schema":1,"name":"LocalTool","publisher":"LocalAuthor","version":"1.0.0","executable":program,"arguments":["--check"],"unsigned":true});
        fs::write(&source, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let plan = preview_import(&source, &settings, &root).unwrap();
        assert!(!plan.replacing);
        apply_import(plan, &settings).unwrap();
        export_manifest(&settings, "LocalTool", &exported).unwrap();
        let text = fs::read_to_string(exported).unwrap();
        assert!(text.contains("LocalAuthor") && !text.contains("credential"));
        let mut changed = manifest.clone();
        changed["arguments"] = json!(["--other"]);
        fs::write(&source, serde_json::to_vec(&changed).unwrap()).unwrap();
        let plan = preview_import(&source, &settings, &root).unwrap();
        assert!(plan.replacing && plan.needs_reapproval);
        fs::write(&source, b"{}").unwrap();
        assert!(apply_import(plan, &settings).is_err());
        assert_eq!(read_config(&settings).unwrap()[0].2, vec!["--check"]);
        changed["name"] = json!(" VS Code ");
        fs::write(&source, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(preview_import(&source, &settings, &root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn importing_registered_symlink_keeps_the_link_path() {
        let (root, settings, program) = fixture();
        let link = root.join("linked");
        std::os::unix::fs::symlink(program, &link).unwrap();
        register(&settings, &root, "Linked", &link, &[]).unwrap();
        let source = root.join("linked.json");
        fs::write(&source, serde_json::to_vec(&json!({"schema":1,"name":"Linked","publisher":"Local","version":"1","executable":link,"arguments":[],"unsigned":true})).unwrap()).unwrap();
        let plan = preview_import(&source, &settings, &root).unwrap();
        assert!(!plan.needs_reapproval);
        apply_import(plan, &settings).unwrap();
        assert_eq!(read_config(&settings).unwrap()[0].1, link);
        fs::remove_dir_all(root).unwrap();
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn fixture() -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "kitweft-ext-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let settings = root.join("config/extensions.json");
        let program = std::env::current_exe().unwrap();
        (root, settings, program)
    }
    #[test]
    fn saved_tool_selection_checks_identity_and_never_runs_commands() {
        let (root, settings, program) = fixture();
        register(&settings, &root, "Editor", &program, &["--local".into()]).unwrap();
        let mut tools = discover(&root, &settings).unwrap();
        let tool = tools
            .iter()
            .find(|tool| tool.name == "Editor")
            .unwrap()
            .clone();
        let key = tool.selection_key().unwrap();
        tools.reverse();
        assert_eq!(tools[saved_selection(&tools, key).unwrap()].name, "Editor");
        tools.push(tool.clone());
        assert_eq!(saved_selection(&tools, key), None);
        let mut changed = tool.clone();
        changed.kind = Kind::Custom(vec!["--different".into()]);
        assert_eq!(saved_selection(&[changed], key), None);
        let mut moved = tool;
        moved.executable = Some(root.join("missing"));
        assert_eq!(moved.selection_key(), None);
        let file = root.join("local");
        fs::write(&file, "one").unwrap();
        moved.executable = Some(file.clone());
        let first = moved.selection_key().unwrap();
        fs::write(file, "replacement").unwrap();
        assert_ne!(moved.selection_key(), Some(first));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn registration_preview_and_removal_do_not_run_programs() {
        let (root, settings, program) = fixture();
        let args = vec!["--folder".into(), "{project}".into(), "{input}".into()];
        register(&settings, &root, "Editor", &program, &args).unwrap();
        let tools = discover(&root, &settings).unwrap();
        let tool = tools.iter().find(|tool| tool.name == "Editor").unwrap();
        let preview = prepare(&root, tool, "한글 with spaces").unwrap();
        assert_eq!(
            preview.arguments,
            [
                "--folder",
                root.canonicalize().unwrap().to_str().unwrap(),
                "한글 with spaces"
            ]
        );
        assert!(prepare(&root, tool, "bad\ncommand").is_err());
        assert!(register(&settings, &root, "Editor", &program, &args).is_err());
        assert!(register(&settings, &root, " Editor ", &program, &args).is_err());
        assert!(register(&settings, &root, " VS Code ", &program, &args).is_err());
        assert!(discover(&root, &settings).is_ok());
        unregister(&settings, "Editor").unwrap();
        assert!(
            discover(&root, &settings)
                .unwrap()
                .iter()
                .all(|tool| tool.name != "Editor")
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn changed_registration_input_and_binary_invalidate_preview_without_launching() {
        let (root, file, _) = fixture();
        let workspace = root.join("project");
        fs::create_dir(&workspace).unwrap();
        let program = root.join("tool.exe");
        fs::write(&program, "fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        register(&file, &workspace, "Fixture", &program, &["{input}".into()]).unwrap();
        let tool = discover(&workspace, &file)
            .unwrap()
            .into_iter()
            .find(|t| t.name == "Fixture")
            .unwrap();
        let plan = prepare(&workspace, &tool, "original").unwrap();
        revalidate(&plan, &file, "original").unwrap();
        assert!(revalidate(&plan, &file, "different").is_err());
        fs::write(&program, "updated fixture").unwrap();
        assert!(revalidate(&plan, &file, "original").is_err());
        let next = prepare(&workspace, &tool, "original").unwrap();
        unregister(&file, "Fixture").unwrap();
        assert!(revalidate(&next, &file, "original").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_file_and_executable_boundaries() {
        let (root, settings, program) = fixture();
        let local = root.join("program");
        fs::write(&local, "untrusted").unwrap();
        assert!(register(&settings, &root, "Local", &local, &[]).is_err());
        let blend = root.join("model.blend");
        fs::write(&blend, "test").unwrap();
        let tool = Tool {
            name: "Blender".into(),
            executable: Some(program),
            kind: Kind::Blender,
        };
        assert_eq!(
            prepare(&root, &tool, "model.blend").unwrap().arguments,
            [blend.canonicalize().unwrap().display().to_string()]
        );
        assert!(prepare(&root, &tool, "../outside.blend").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn registration_follows_updated_symlink() {
        use std::os::unix::fs::symlink;
        let (root, settings, _) = fixture();
        let link = root.join("linked-tool");
        symlink("/bin/sh", &link).unwrap();
        register(&settings, &root, "Linked", &link, &[]).unwrap();
        fs::remove_file(&link).unwrap();
        symlink("/usr/bin/true", &link).unwrap();
        let item = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|tool| tool.name == "Linked")
            .unwrap();
        assert_eq!(
            item.executable.unwrap(),
            Path::new("/usr/bin/true").canonicalize().unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn placeholders_do_not_rewrite_resolved_project_path() {
        let (parent, settings, program) = fixture();
        let root = parent.join("{input}");
        fs::create_dir(&root).unwrap();
        register(
            &settings,
            &root,
            "Template",
            &program,
            &["{project}".into(), "{input}".into()],
        )
        .unwrap();
        let item = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|tool| tool.name == "Template")
            .unwrap();
        let plan = prepare(&root, &item, "changed").unwrap();
        assert_eq!(
            plan.arguments,
            [
                root.canonicalize().unwrap().display().to_string(),
                "changed".into()
            ]
        );
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn inspection_output_wait_has_a_deadline() {
        let (_sender, receiver) = mpsc::sync_channel(1);
        let deadline = Instant::now() + Duration::from_millis(8);
        assert_eq!(
            receive_before(receiver, deadline).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    signature: Option<signature::Proof>,
    unsigned: bool,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub executable: PathBuf,
    resolved_executable: PathBuf,
    pub arguments: Vec<String>,
    pub replacing: bool,
    pub needs_reapproval: bool,
    source: PathBuf,
    source_bytes: Vec<u8>,
    settings_bytes: Vec<u8>,
    workspace: PathBuf,
}
impl ImportPlan {
    pub fn signature_verified(&self) -> bool {
        self.signature.is_some()
    }
}
fn declared_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogEntry {
    pub verified_at_search: bool,
    pub manifest: PathBuf,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub needs_reapproval: bool,
}

/// Browse explicit local manifests. Signature verification is deferred until explicit preview.
pub fn catalog(
    directory: &Path,
    query: &str,
    settings: &Path,
    workspace: &Path,
) -> io::Result<Vec<CatalogEntry>> {
    if !directory.is_absolute()
        || directory.is_symlink()
        || !directory.is_dir()
        || query.len() > 160
    {
        return Err(io::Error::other(
            "Choose an existing absolute local catalog folder",
        ));
    }
    let mut paths = fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    if paths.len() > 128 {
        return Err(io::Error::other("Local catalog exceeds 128 entries"));
    }
    paths.sort_by_key(|entry| entry.file_name());
    let query = query.to_lowercase();
    let mut items = Vec::new();
    for entry in paths {
        if entry.path().extension().is_none_or(|ext| ext != "json") || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Ok(plan) = parse_import(&entry.path(), settings, workspace) else {
            continue;
        };
        if !query.is_empty()
            && ![&plan.name, &plan.publisher, &plan.version]
                .iter()
                .any(|value| value.to_lowercase().contains(&query))
        {
            continue;
        }
        items.push(CatalogEntry {
            verified_at_search: false,
            manifest: entry.path(),
            name: plan.name,
            publisher: plan.publisher,
            version: plan.version,
            needs_reapproval: plan.needs_reapproval,
        });
    }
    Ok(items)
}

pub fn preview_import(source: &Path, settings: &Path, workspace: &Path) -> io::Result<ImportPlan> {
    let mut plan = parse_import(source, settings, workspace)?;
    plan.signature = signature::verify(
        &plan.source,
        settings,
        &plan.publisher,
        &plan.source_bytes,
        plan.unsigned,
    )?;
    Ok(plan)
}
fn parse_import(source: &Path, settings: &Path, workspace: &Path) -> io::Result<ImportPlan> {
    if !source.is_absolute() || source.is_symlink() {
        return Err(io::Error::other("Choose an absolute manifest path"));
    }
    let workspace = workspace.canonicalize()?;
    let source = source.canonicalize()?;
    let meta = source.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_CONFIG {
        return Err(io::Error::other("Invalid adapter manifest"));
    }
    let source_bytes = fs::read(&source)?;
    let data = unique_settings(&source_bytes)?;
    let object = data
        .as_object()
        .ok_or_else(|| io::Error::other("Invalid adapter manifest"))?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "schema" | "name" | "publisher" | "version" | "executable" | "arguments" | "unsigned"
        )
    }) || data["schema"] != 1
        || !data["unsigned"].is_boolean()
    {
        return Err(io::Error::other(
            "Unsupported or non-declarative adapter manifest",
        ));
    }
    let name = data["name"]
        .as_str()
        .ok_or_else(|| io::Error::other("Adapter name missing"))?;
    let publisher = data["publisher"]
        .as_str()
        .ok_or_else(|| io::Error::other("Publisher missing"))?;
    let version = data["version"]
        .as_str()
        .ok_or_else(|| io::Error::other("Version missing"))?;
    let program = data["executable"]
        .as_str()
        .ok_or_else(|| io::Error::other("Executable missing"))?;
    let arguments = serde_json::from_value::<Vec<String>>(data["arguments"].clone())?;
    reject_credentials(&arguments)?;
    if name != name.trim()
        || !valid_name(name)
        || !valid_name(publisher)
        || !declared_version(version)
        || !valid_arguments(&arguments)
        || reserved(name)
    {
        return Err(io::Error::other("Invalid adapter manifest fields"));
    }
    let resolved_executable = executable(Path::new(program), &workspace)?;
    let executable = PathBuf::from(program);
    let settings_bytes = config_bytes(settings)?;
    let settings_data = config_value(&settings_bytes)?;
    let registered = tools_in(&settings_data)?;
    ensure_general_tool(&settings_data, name)?;
    let current = registered.iter().find(|(existing, _, _)| existing == name);
    Ok(ImportPlan {
        signature: None,
        unsigned: data["unsigned"] == true,
        name: name.into(),
        publisher: publisher.into(),
        version: version.into(),
        executable: executable.clone(),
        resolved_executable,
        arguments: arguments.clone(),
        replacing: current.is_some(),
        needs_reapproval: current
            .is_some_and(|(_, path, args)| path != &executable || args != &arguments),
        source,
        source_bytes,
        settings_bytes,
        workspace,
    })
}
pub fn apply_import(plan: ImportPlan, settings: &Path) -> io::Result<()> {
    let _lock = settings_lock(settings)?;
    if preview_import(&plan.source, settings, &plan.workspace)? != plan {
        return Err(io::Error::other(
            "Manifest or registration changed. Preview again",
        ));
    }
    let mut data = config_value(&plan.settings_bytes)?;
    let tools = data["tools"]
        .as_array_mut()
        .ok_or_else(|| io::Error::other("Invalid extension list"))?;
    let entry = json!({"name":plan.name,"executable":plan.executable,"arguments":plan.arguments,"publisher":plan.publisher,"declaredVersion":plan.version,"unsigned":true});
    if let Some(current) = tools.iter_mut().find(|row| row["name"] == plan.name) {
        *current = entry;
    } else {
        tools.push(entry);
    }
    write_config(settings, &plan.settings_bytes, &data)
}
pub fn export_manifest(settings: &Path, name: &str, destination: &Path) -> io::Result<()> {
    if !destination.is_absolute() {
        return Err(io::Error::other("Choose an absolute export path"));
    }
    let data = config_value(&config_bytes(settings)?)?;
    let rows = tools_in(&data)?;
    ensure_general_tool(&data, name)?;
    let (_, path, args) = rows
        .iter()
        .find(|(registered, _, _)| registered == name)
        .ok_or_else(|| io::Error::other("Adapter not registered"))?;
    reject_credentials(args)?;
    let source = data["tools"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == name))
        .ok_or_else(|| io::Error::other("Adapter metadata missing"))?;
    let publisher = source["publisher"]
        .as_str()
        .ok_or_else(|| io::Error::other("Publisher missing; import a versioned manifest first"))?;
    let version = source["declaredVersion"]
        .as_str()
        .ok_or_else(|| io::Error::other("Version missing; import a versioned manifest first"))?;
    let manifest = json!({"schema":1,"name":name,"publisher":publisher,"version":version,"executable":path,"arguments":args,"unsigned":true});
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)?;
    let result = serde_json::to_writer_pretty(&mut file, &manifest)
        .map_err(io::Error::from)
        .and_then(|_| file.sync_all());
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

#[cfg(test)]
mod catalog_tests {
    use super::*;
    #[test]
    fn local_catalog_search_and_permission_escalation() {
        let root = std::env::temp_dir().join(format!("kw-catalog-{}", std::process::id()));
        let workspace = root.join("workspace");
        let directory = root.join("catalog");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&directory).unwrap();
        let exe = std::env::current_exe().unwrap();
        let source = directory.join("one.json");
        let settings = root.join("settings.json");
        let manifest = json!({"schema":1,"name":"Formatter","publisher":"Example","version":"2.0","executable":exe,"arguments":["--check"],"unsigned":true});
        fs::write(&source, manifest.to_string()).unwrap();
        assert_eq!(
            catalog(&directory, "example", &settings, &workspace)
                .unwrap()
                .len(),
            1
        );
        assert!(
            catalog(&directory, "other", &settings, &workspace)
                .unwrap()
                .is_empty()
        );
        apply_import(
            preview_import(&source, &settings, &workspace).unwrap(),
            &settings,
        )
        .unwrap();
        let changed = json!({"schema":1,"name":"Formatter","publisher":"Example","version":"3.0","executable":exe,"arguments":["--write"],"unsigned":true});
        fs::write(&source, changed.to_string()).unwrap();
        let row = catalog(&directory, "formatter", &settings, &workspace).unwrap();
        assert!(row[0].needs_reapproval);
        fs::remove_dir_all(root).unwrap();
    }
}
