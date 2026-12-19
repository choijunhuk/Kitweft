//! Auditing is text-only. Resolving a selected server requires an explicit registration review.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub source: &'static str,
    pub name: String,
    pub notes: Vec<&'static str>,
    pub can_review: bool,
}

const LOCAL: &str = "Kitweft";
const PROJECT: &str = ".mcp.json";
fn row(source: &'static str, name: &str) -> Finding {
    let label = if valid_name(name)
        && !crate::memory::sensitive(name)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.".contains(c))
    {
        name
    } else {
        "[name hidden]"
    };
    Finding {
        source,
        name: label.to_string(),
        notes: Vec::new(),
        can_review: false,
    }
}

fn declarations(file: &Path) -> io::Result<serde_json::Map<String, Value>> {
    let meta = match file.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(serde_json::Map::new()),
        other => other?,
    };
    if !meta.is_file() || meta.len() > MAX_CONFIG {
        return Err(io::Error::other("Unsafe MCP settings file"));
    }
    let mut bytes = Vec::new();
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let input = options.open(file)?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular MCP settings file"));
    }
    input.take(MAX_CONFIG + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG {
        return Err(io::Error::other("MCP settings too large"));
    }
    let data = unique_settings(&bytes)?;
    let servers = data["mcpServers"]
        .as_object()
        .filter(|v| v.len() <= 128)
        .ok_or_else(|| io::Error::other("Invalid MCP list"))?;
    Ok(servers.clone())
}

#[cfg(windows)]
pub(super) fn local_program(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
}
#[cfg(not(windows))]
pub(super) fn local_program(path: &Path) -> bool {
    path.is_absolute() && !path.as_os_str().as_encoded_bytes().starts_with(b"//")
}

pub(super) fn check_direct(program: &Path, args: &[String]) -> io::Result<()> {
    if !match args {
        [] => true,
        [mode] => matches!(mode.as_str(), "--stdio" | "stdio" | "mcp" | "--mcp"),
        [a, b] => matches!(
            (a.as_str(), b.as_str()),
            ("--transport", "stdio") | ("mcp", "--stdio")
        ),
        _ => false,
    } {
        return Err(io::Error::other(
            "Use manual registration for custom arguments",
        ));
    }
    let stem = program
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "env"
            | "nice"
            | "time"
            | "open"
            | "sudo"
            | "nohup"
            | "xargs"
            | "git"
            | "java"
            | "lua"
            | "tclsh"
            | "exec"
            | "doas"
            | "pkexec"
            | "start"
            | "rundll32"
            | "mshta"
            | "cmd"
            | "curl"
            | "wget"
            | "node"
            | "nodejs"
            | "ruby"
            | "perl"
            | "php"
            | "deno"
            | "bun"
            | "uv"
            | "npm"
            | "pnpm"
            | "yarn"
            | "osascript"
            | "wscript"
            | "cscript"
    ) || stem.starts_with("python")
    {
        return Err(io::Error::other(
            "Use manual registration to review interpreter scripts separately",
        ));
    }
    Ok(())
}
fn direct_server(name: &str, entry: &Value) -> Option<(PathBuf, Vec<String>)> {
    if name.trim() != name
        || name == "[name hidden]"
        || row(PROJECT, name).name != name
        || entry
            .as_object()?
            .keys()
            .any(|k| !matches!(k.as_str(), "command" | "args" | "type"))
        || entry.get("type").is_some_and(|kind| kind != "stdio")
    {
        return None;
    }
    let command = entry["command"].as_str()?;
    let path = Path::new(command);
    if !path.is_absolute()
        || !local_program(path)
        || is_launcher(path)
        || command.chars().any(char::is_control)
        || crate::memory::sensitive(command)
    {
        return None;
    }
    let args: Vec<String> =
        serde_json::from_value(entry.get("args").cloned().unwrap_or_else(|| json!([]))).ok()?;
    if !safe_mcp_args(&args) || check_direct(path, &args).is_err() {
        return None;
    }
    Some((path.to_owned(), args))
}

#[derive(PartialEq, Eq)]
pub struct Registration {
    declared: PathBuf,
    settings: PathBuf,
    plan: Plan,
    update: Option<PinUpdate>,
}
#[derive(PartialEq, Eq)]
struct PinUpdate {
    settings: Vec<u8>,
    index: usize,
    old: Option<String>,
}
impl Registration {
    pub fn description(&self) -> String {
        match &self.update {
            None => self.plan.summary.clone(),
            Some(pin) => format!(
                "Previous SHA-256  {}\n{}",
                pin.old.as_deref().unwrap_or("—"),
                self.plan.summary
            ),
        }
    }
    pub fn is_update(&self) -> bool {
        self.update.is_some()
    }
    pub fn name(&self) -> &str {
        &self.plan.name
    }
}

pub fn review_registration(root: &Path, settings: &Path, name: &str) -> io::Result<Registration> {
    let root = root.canonicalize()?;
    let entries = declarations(&root.join(PROJECT))?;
    if let Some(reason) = conflict(&entries, &read_config(settings)?, name) {
        return Err(io::Error::other(reason));
    }
    let (declared, args) = entries
        .get(name)
        .and_then(|v| direct_server(name, v))
        .ok_or_else(|| {
            io::Error::other(
                "Choose a local stdio server without environment settings or substitutions",
            )
        })?;
    let program = check_mcp(&root, &declared, &args)?;
    let tool = Tool {
        name: name.to_owned(),
        executable: Some(program),
        kind: Kind::ProjectMcp(args, None),
    };
    let plan = prepare_action(&root, &tool, "", Discovery::Mcp)?;
    Ok(Registration {
        declared,
        settings: settings.to_owned(),
        update: None,
        plan,
    })
}

/// Preview a user-entered server without executing it or reading project declarations.
pub fn review_manual(
    root: &Path,
    settings: &Path,
    name: &str,
    declared: &Path,
    args: &[String],
) -> io::Result<Registration> {
    let name = name.trim();
    if !valid_name(name)
        || reserved(name)
        || read_config(settings)?
            .iter()
            .any(|(existing, _, _)| existing.eq_ignore_ascii_case(name))
    {
        return Err(io::Error::other("Choose a unique MCP server name"));
    }
    let tool = Tool {
        name: name.into(),
        executable: Some(check_mcp(root, declared, args)?),
        kind: Kind::ManualMcp(args.to_vec(), None),
    };
    Ok(Registration {
        declared: declared.to_owned(),
        settings: settings.to_owned(),
        plan: prepare_action(root, &tool, "", Discovery::Mcp)?,
        update: None,
    })
}

/// Review only the executable at the existing registered path. Never import a replacement command.
pub fn review_digest(root: &Path, settings: &Path, name: &str) -> io::Result<Registration> {
    let bytes = config_bytes(settings)?;
    let data = config_value(&bytes)?;
    let (index, (_, declared, args)) = tools_in(&data)?
        .into_iter()
        .enumerate()
        .find(|(_, row)| row.0 == name)
        .ok_or_else(|| io::Error::other("MCP registration missing"))?;
    let entry = &data["tools"][index];
    let manual = entry["source"] == "manual-mcp";
    if (!manual && entry["source"] != "project-mcp") || declared.canonicalize()? != declared {
        return Err(io::Error::other(
            "Review the original project declaration again",
        ));
    }
    let old = entry
        .get("executableSha256")
        .map(|value| {
            value
                .as_str()
                .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(String::from)
                .ok_or_else(|| {
                    io::Error::other("Invalid stored digest. Remove and register again.")
                })
        })
        .transpose()?;
    let tool = Tool {
        name: name.into(),
        executable: Some(declared.clone()),
        kind: if manual {
            Kind::ManualMcp(args, None)
        } else {
            Kind::ProjectMcp(args, None)
        },
    };
    let plan = prepare_action(root, &tool, "", Discovery::Mcp)?;
    if old == plan.executable_sha256 {
        return Err(io::Error::other(
            "Executable still matches its registered digest",
        ));
    }
    Ok(Registration {
        declared,
        settings: settings.to_owned(),
        plan,
        update: Some(PinUpdate {
            settings: bytes,
            index,
            old,
        }),
    })
}

pub fn register_reviewed(root: &Path, settings: &Path, review: Registration) -> io::Result<()> {
    let manual = matches!(review.plan.kind, Kind::ManualMcp(..));
    let current = if review.is_update() {
        review_digest(root, settings, review.name())?
    } else if manual {
        review_manual(
            root,
            settings,
            review.name(),
            &review.declared,
            &review.plan.arguments,
        )?
    } else {
        review_registration(root, settings, review.name())?
    };
    if current != review {
        return Err(io::Error::other(
            "Server declaration or executable changed. Review again.",
        ));
    }
    let hash = review
        .plan
        .executable_sha256
        .as_deref()
        .ok_or_else(|| io::Error::other("Missing reviewed MCP digest"))?;
    if let Some(pin) = &review.update {
        let _lock = settings_lock(settings)?;
        let mut data = config_value(&pin.settings)?;
        data["tools"][pin.index]["executableSha256"] = json!(hash);
        return write_config(settings, &pin.settings, &data);
    }
    register_tool(
        settings,
        root,
        review.name(),
        &review.plan.executable,
        &review.plan.arguments,
        Some((if manual { "manual-mcp" } else { "project-mcp" }, hash)),
    )
}

type LocalTool = (String, PathBuf, Vec<String>);

fn conflict(
    servers: &serde_json::Map<String, Value>,
    local: &[LocalTool],
    name: &str,
) -> Option<&'static str> {
    if servers
        .keys()
        .any(|key| key != name && key.eq_ignore_ascii_case(name))
    {
        Some("Project server names differ only by case. Choose distinct names.")
    } else if local.iter().any(|(n, _, _)| n.eq_ignore_ascii_case(name)) {
        Some("A local registration already uses this name")
    } else {
        None
    }
}

fn project_rows(file: &Path, local: Option<&[LocalTool]>) -> io::Result<Vec<Finding>> {
    let servers = declarations(file)?;
    let mut findings = Vec::new();
    for (name, entry) in &servers {
        let mut item = row(PROJECT, name);
        if entry.get("env").is_some()
            || entry.get("headers").is_some()
            || entry.get("envFile").is_some()
        {
            item.notes
                .push("Review environment and headers. Keep secrets out of version control.");
        }
        if entry.get("url").is_some() || entry.get("type").is_some_and(|v| v != "stdio") {
            item.notes
                .push("Remote or unsupported transport. Verify the destination separately.");
        } else {
            match entry["command"].as_str() {
                Some(program) if !program.is_empty() && !program.chars().any(char::is_control) => {
                    let path = Path::new(program);
                    if !path.is_absolute() {
                        item.notes
                            .push("Use an absolute executable outside the project.");
                    }
                    if super::is_launcher(path) {
                        item.notes
                            .push("Review shell or package runner. Prefer an installed server.");
                    }
                }
                _ => item.notes.push("Missing or invalid server command."),
            }
            let args = entry.get("args").cloned().unwrap_or_else(|| json!([]));
            match serde_json::from_value::<Vec<String>>(args) {
                Ok(args) if super::safe_mcp_args(&args) => (),
                _ => item
                    .notes
                    .push("Review arguments for credentials, substitutions and script execution."),
            }
        }
        match local {
            None => item
                .notes
                .push("Repair local settings before registration."),
            Some(tools) => match conflict(&servers, tools, name) {
                Some(reason) => item.notes.push(reason),
                None => item.can_review = direct_server(name, entry).is_some(),
            },
        }
        if item.notes.is_empty() && !item.can_review {
            item.notes
                .push("Manual review required. Unsupported settings will not be copied.");
        }
        if item.notes.is_empty() {
            item.notes
                .push("Declaration only. Verify the executable and publisher before trusting it.");
        }
        findings.push(item);
    }
    Ok(findings)
}

pub fn inspect(root: &Path, settings: &Path) -> Vec<Finding> {
    let mut findings = Vec::new();
    let local = read_config(settings);
    match &local {
        Ok(tools) => {
            for (name, path, args) in tools {
                let mut item = row(LOCAL, name);
                if !safe_mcp_args(args) {
                    item.notes
                        .push("Use fixed MCP arguments without secrets, URLs or substitution.");
                }
                if check_mcp(root, path, &[]).is_err() {
                    item.notes.push(
                        "Review executable location, availability, permissions and launcher type.",
                    );
                }
                if item.notes.is_empty() {
                    item.notes
                        .push("Basic checks passed. Publisher and runtime behavior not verified.");
                }
                findings.push(item);
            }
        }
        Err(_) => findings.push(Finding {
            source: LOCAL,
            name: "extensions.json".into(),
            can_review: false,
            notes: vec!["Settings unreadable. Inspect the local file before continuing."],
        }),
    }
    match project_rows(&root.join(PROJECT), local.as_deref().ok()) {
        Ok(rows) => findings.extend(rows),
        Err(_) => findings.push(Finding {
            source: PROJECT,
            name: "[unreadable]".into(),
            can_review: false,
            notes: vec![
                "Expected a small regular JSON file with unique keys and at most 128 MCP servers.",
            ],
        }),
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_server_settings_are_rejected_before_review() {
        for input in [
            r#"{"mcpServers":{},"mcpServers":{}}"#,
            r#"{"mcpServers":{"abc":{},"a\u0062c":{}}}"#,
            r#"{"tools":[{"command":"first","command":"second"}]}"#,
        ] {
            assert!(unique_settings(input.as_bytes()).is_err());
        }
        let valid = json!({"mcpServers":{"a:b":{"args":["\\", "\"quoted\":", "C:\\tools\\"]}}});
        assert_eq!(
            unique_settings(&serde_json::to_vec(&valid).unwrap()).unwrap(),
            valid
        );
    }
    #[test]
    fn selected_stdio_registration_requires_an_unchanged_review() {
        let dir = std::env::temp_dir().join(format!("kw-register-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let root = dir.join("project");
        fs::create_dir(&root).unwrap();
        let settings = dir.join("local.json");
        let project = root.join(PROJECT);
        let program = std::env::current_exe().unwrap();
        let change = |args: Value| {
            fs::write(&project,json!({"mcpServers":{"Example":{"type":"stdio","command":program,"args":args},"Private":{"command":program,"env":{"KEY":"secret-value"}}}}).to_string()).unwrap();
        };
        change(json!(["--stdio"]));
        let rows = inspect(&root, &settings);
        assert_eq!(rows.iter().filter(|row| row.can_review).count(), 1);
        assert!(review_registration(&root, &settings, "Private").is_err());
        let plan = review_registration(&root, &settings, "Example").unwrap();
        assert!(!plan.description().contains("secret-value"));
        fs::write(&project,json!({"mcpServers":{"Example":{"command":program,"args":["--stdio"]},"EXAMPLE":{"command":program}}}).to_string()).unwrap();
        let duplicates = inspect(&root, &settings);
        assert_eq!(duplicates.len(), 2);
        assert!(duplicates.iter().all(|r| !r.can_review && r.notes.iter().any(|n|n.contains("differ only by case"))));
        assert!(register_reviewed(&root, &settings, plan).is_err());
        change(json!(["--stdio"]));
        let plan = review_registration(&root, &settings, "Example").unwrap();
        assert!(!settings.exists());
        change(json!(["--transport", "stdio"]));
        assert!(register_reviewed(&root, &settings, plan).is_err());
        assert!(!settings.exists());
        for args in [
            json!(["--token", "example"]),
            json!(["${HOME}"]),
            json!(["--eval=test"]),
            json!(["-c", "echo"]),
        ] {
            change(args);
            assert!(review_registration(&root, &settings, "Example").is_err());
        }
        change(json!(["--stdio"]));
        let original = json!({"version":1,"future":{"enabled":true},"tools":[{"name":"Existing","executable":program,"arguments":[],"future":42}]});
        fs::write(&settings, original.to_string()).unwrap();
        let before = fs::read(&project).unwrap();
        let plan = review_registration(&root, &settings, "Example").unwrap();
        register_reviewed(&root, &settings, plan).unwrap();
        assert_eq!(fs::read(&project).unwrap(), before);
        assert!(
            !fs::read_to_string(&settings)
                .unwrap()
                .contains("secret-value")
        );
        assert_eq!(read_config(&settings).unwrap()[1].2, ["--stdio"]);
        assert!(inspect(&root, &settings).iter().any(|r| r.source == PROJECT
            && r.name == "Example"
            && !r.can_review
            && r.notes.iter().any(|n| n.contains("already uses"))));
        let selected = discover(&root, &settings)
            .unwrap()
            .into_iter()
            .find(|tool| tool.name == "Example")
            .unwrap();
        assert!(matches!(selected.kind, Kind::ProjectMcp(..)));
        assert!(prepare(&root, &selected, "").is_err());
        assert!(
            prepare_mcp(&root, &selected)
                .unwrap()
                .summary
                .contains("unsigned")
        );
        assert!(check_direct(Path::new("/usr/bin/nice"), &[]).is_err());
        assert!(
            check_direct(
                Path::new("/opt/server"),
                &["--config".into(), "local".into()]
            )
            .is_err()
        );
        assert!(review_registration(&root, &settings, "Example").is_err());
        unregister(&settings, "Example").unwrap();
        assert_eq!(
            config_value(&config_bytes(&settings).unwrap()).unwrap(),
            original
        );
        let previous = config_bytes(&settings).unwrap();
        fs::write(&settings, b"{}").unwrap();
        assert!(write_config(&settings, &previous, &original).is_err());
        assert_eq!(fs::read(&settings).unwrap(), b"{}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_omits_sensitive_fields_and_never_runs_declared_programs() {
        let root = std::env::temp_dir().join(format!(
            "kw-audit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let settings = root.join("extensions.json");
        let config = root.join(PROJECT);
        fs::write(&config,json!({"mcpServers":{
            "local":{"command":"npx","args":["--token","PRIVATE_TEST_VALUE"],"env":{"TOKEN":"PRIVATE_TEST_VALUE"}},
            "remote":{"url":"https://PRIVATE_TEST_VALUE","headers":{"Authorization":"PRIVATE_TEST_VALUE"}},
            "shell":{"command":"/bin/sh","args":["-c",format!("echo ran > {}",root.join("ran").display())]},
            "good":{"command":"/opt/tools/server","args":["--stdio"]}
        }}).to_string()).unwrap();
        fs::write(&settings,json!({"version":1,"tools":[{"name":"example","executable":root.join("missing"),"arguments":["--password","PRIVATE_TEST_VALUE"]}]}).to_string()).unwrap();
        let results = inspect(&root, &settings);
        assert_eq!(results.len(), 5);
        assert!(
            results
                .iter()
                .any(|r| r.name == "local" && r.notes.len() == 4)
        );
        assert!(
            results
                .iter()
                .any(|r| r.name == "example" && r.notes.len() == 2)
        );
        assert!(!format!("{results:?}").contains("PRIVATE_TEST_VALUE"));
        assert!(!root.join("ran").exists());
        fs::write(&config, b"bad").unwrap();
        assert_eq!(inspect(&root, &settings).len(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}
