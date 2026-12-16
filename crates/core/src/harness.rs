//! Use the installed personal harness. Repository-local scripts are not candidates.
use serde_json::Value;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub fn installed() -> Option<PathBuf> {
    script_at(&PathBuf::from(
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?,
    ))
}

fn script_at(home: &Path) -> Option<PathBuf> {
    if !home.is_absolute() {
        return None;
    }
    let script = home
        .join("ai-harness/checks/project.py")
        .canonicalize()
        .ok()?;
    script.is_file().then_some(script)
}

pub fn inspect(root: &Path, resume: bool) -> io::Result<String> {
    let program =
        installed().ok_or_else(|| io::Error::other("Local AI harness is not installed"))?;
    let root = root.canonicalize()?;
    let state = run(&program, &root, "status")?;
    if resume {
        if state["handoff"] != true {
            return Err(io::Error::other("No saved handoff for this workspace"));
        }
        let report = run(&program, &root, "resume")?;
        return Ok(serde_json::to_string_pretty(&report)?);
    }
    format_status(&state)
}

/// Only called by the explicit private-project creation action.
pub fn new_private_rust(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let program = installed()
        .ok_or_else(|| io::Error::other("Install the personal harness or use New folder."))?;
    scaffold(parent, name, |dir, action, args| {
        request(&program, dir, action, args)
    })
}

fn scaffold(
    parent: &Path,
    name: &str,
    mut call: impl FnMut(&Path, &str, &[&str]) -> io::Result<Value>,
) -> io::Result<PathBuf> {
    use std::{fs, io::Write};
    let parent = parent.canonicalize()?;
    let name = name.trim();
    if matches!(name, "build" | "deps" | "examples" | "incremental") {
        return Err(io::Error::other(
            "This name is reserved for Cargo output. Choose a different project name.",
        ));
    }
    if name.len() > 64
        || !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err(io::Error::other(
            "Use a Rust project name beginning with a letter, followed by letters, numbers, - or _.",
        ));
    }
    if parent.ancestors().any(|p| {
        [
            ".git",
            ".hg",
            ".svn",
            "AGENTS.md",
            "AGENTS.override.md",
            "CLAUDE.md",
            "GEMINI.md",
        ]
        .iter()
        .any(|marker| match p.join(marker).symlink_metadata() {
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        })
    }) {
        return Err(io::Error::other(
            "Choose a parent outside repositories and inherited project instructions.",
        ));
    }
    let root = crate::catalog::create_folder(&parent, name)?;
    let mut setup = || -> io::Result<()> {
        let token = call(&root, "prepare", &["--new-private"])?;
        let token = token
            .as_str()
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| io::Error::other("Harness did not issue a preparation token"))?;
        if root.canonicalize()? != root || root.read_dir()?.next().is_some() {
            return Err(io::Error::other("New folder changed during preparation"));
        }
        fs::create_dir(root.join("src"))?;
        for (path, contents) in [
            (
                "Cargo.toml",
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n"
                ),
            ),
            (
                "src/main.rs",
                "fn main() {\n    println!(\"Hello, world!\");\n}\n".into(),
            ),
            (".gitignore", "/target/\n".into()),
        ] {
            let path = root.join(path);
            if path
                .parent()
                .is_none_or(|dir| dir.canonicalize().ok().as_deref() != Some(dir))
            {
                return Err(io::Error::other("New project path changed"));
            }
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?
                .write_all(contents.as_bytes())?;
        }
        call(&root, "start", &["--new-private", "--prepared", token])?;
        Ok(())
    };
    setup().map_err(|e| {
        io::Error::other(format!(
            "Setup stopped. Inspect {} before trying again · {e}",
            root.display()
        ))
    })?;
    Ok(root)
}

fn format_status(state: &Value) -> io::Result<String> {
    let baseline = state["baseline"]
        .as_bool()
        .ok_or_else(|| io::Error::other("Unexpected harness response"))?;
    let mut summary = format!(
        "Harness · {}   |   Handoff · {}",
        if baseline {
            "configured"
        } else {
            "review needed"
        },
        if state["handoff"] == true {
            "available"
        } else {
            "none"
        }
    );
    for (label, field) in [
        ("Changed sources", "sources_changed"),
        ("Edited instructions", "edited"),
    ] {
        for path in state[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            summary.push_str(&format!("\n{label} · {path}"));
        }
    }
    Ok(summary)
}

pub fn gates(root: &Path) -> io::Result<String> {
    let program =
        installed().ok_or_else(|| io::Error::other("Local AI harness is not installed"))?;
    let root = root.canonicalize()?;
    let list = request(&program, &root, "gate", &["--list-ledgers"])?;
    let ids = list
        .as_array()
        .ok_or_else(|| io::Error::other("Unexpected ledger list"))?;
    let mut lines = vec![format!("{} local scope records · read only", ids.len())];
    for id in ids.iter().take(8) {
        let id = id
            .as_str()
            .filter(|s| s.len() == 24 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| io::Error::other("Invalid ledger identifier"))?;
        let result =
            request(&program, &root, "gate", &["--ledger", id]).and_then(|v| gate_summary(&v, id));
        lines.push(result.unwrap_or_else(|e| format!("{id} · {e}")));
    }
    if ids.len() > 8 {
        lines.push("Showing the first eight records".into());
    }
    Ok(lines.join("\n"))
}

fn gate_summary(data: &Value, id: &str) -> io::Result<String> {
    let invalid = || io::Error::other("Unexpected gate response");
    if data["ledger"] != id {
        return Err(invalid());
    }
    let revision = data["revision"].as_u64().ok_or_else(invalid)?;
    let decision = match data["decision"].as_str() {
        Some("CONTINUE") => "Continue",
        Some("BLOCKED") => "Blocked",
        Some("REVIEW") => "Ready for review",
        _ => return Err(invalid()),
    };
    let items = data["items"].as_object().ok_or_else(invalid)?;
    let stale = data["stale"].as_array().ok_or_else(invalid)?;
    let blocked = data["blocked"].as_array().ok_or_else(invalid)?;
    let checked = items
        .iter()
        .filter(|(key, item)| {
            item[1] == "done" && !stale.iter().any(|v| v.as_str() == Some(key.as_str()))
        })
        .count();
    let mut lines = vec![format!(
        "{id} · r{revision} · {decision} · {checked}/{} verified · {} stale · {} blocked",
        items.len(),
        stale.len(),
        blocked.len()
    )];
    for key in data["next"]
        .as_str()
        .into_iter()
        .filter(|next| !blocked.iter().any(|v| v.as_str() == Some(*next)))
        .chain(blocked.iter().filter_map(Value::as_str))
        .take(6)
    {
        if let Some(label) = items.get(key).and_then(|row| row[0].as_str()) {
            lines.push(format!(
                "{} · {}",
                if blocked.iter().any(|v| v == key) {
                    "Blocked"
                } else {
                    "Next"
                },
                label
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(120)
                    .collect::<String>()
            ));
        }
    }
    Ok(lines.join("\n"))
}

fn run(program: &Path, root: &Path, action: &str) -> io::Result<Value> {
    request(program, root, action, &[])
}

fn request(program: &Path, root: &Path, action: &str, args: &[&str]) -> io::Result<Value> {
    #[cfg(not(windows))]
    let mut command = {
        let python = [
            "/opt/homebrew/bin/python3",
            "/usr/local/bin/python3",
            #[cfg(target_os = "macos")]
            "/Library/Developer/CommandLineTools/usr/bin/python3",
            #[cfg(target_os = "macos")]
            "/Applications/Xcode.app/Contents/Developer/usr/bin/python3",
            #[cfg(not(target_os = "macos"))]
            "/usr/bin/python3",
        ]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .ok_or_else(|| io::Error::other("Python 3 is unavailable"))?;
        Command::new(python)
    };
    #[cfg(windows)]
    let mut command = {
        let launcher = [
            ("SystemRoot", "py.exe"),
            ("LOCALAPPDATA", "Programs/Python/Launcher/py.exe"),
        ]
        .into_iter()
        .filter_map(|(key, suffix)| Some(PathBuf::from(std::env::var_os(key)?).join(suffix)))
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| io::Error::other("Python 3 launcher is unavailable"))?;
        let mut command = Command::new(launcher);
        command.args(["-3", "-X", "utf8"]);
        command
    };
    let mut child = command
        .arg("-IBS")
        .arg(program)
        .arg(action)
        .arg(root)
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let pipe = child.stdout.take().unwrap();
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(1_048_577).read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    });
    let until = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(code) = child.try_wait()? {
            break code;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    while !read.is_finished() {
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let bytes = read
        .join()
        .map_err(|_| io::Error::other("Failed to read harness output"))??;
    if bytes.len() > 1_048_576 {
        return Err(io::Error::other("Harness report exceeds 1 MiB"));
    }
    if status.success() && matches!(action, "prepare" | "start") {
        return if action == "prepare" {
            Ok(Value::String(
                String::from_utf8(bytes)
                    .map_err(io::Error::other)?
                    .trim()
                    .to_owned(),
            ))
        } else {
            Ok(Value::Null)
        };
    }
    let data: Value = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("No readable harness report"))?;
    if status.success()
        || (action == "gate"
            && matches!(
                (status.code(), data["decision"].as_str()),
                (Some(3), Some("CONTINUE")) | (Some(4), Some("BLOCKED"))
            ))
        || (action == "status" && status.code() == Some(1) && data["baseline"].is_boolean())
    {
        Ok(data)
    } else {
        Err(io::Error::other("Harness declined this operation"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_evidence_and_private_details_are_not_passes() {
        let data = serde_json::json!({"ledger":"fixture","revision":3,"decision":"CONTINUE","items":{"a":["code","done","private"],"b":["screen","blocked","private"],"c":["tests","doing"]},"blocked":["b"],"next":"c","stale":["a"]});
        let text = gate_summary(&data, "fixture").unwrap();
        assert!(
            text.contains("0/3")
                && text.contains("Blocked · screen")
                && text.contains("Next · tests")
        );
        assert!(!text.contains("private"));
        let mut duplicate = data.clone();
        duplicate["next"] = "b".into();
        assert_eq!(
            gate_summary(&duplicate, "fixture")
                .unwrap()
                .matches("Blocked · screen")
                .count(),
            1
        );
        assert!(script_at(Path::new("")).is_none() && script_at(Path::new("relative")).is_none());
        assert!(gate_summary(&data, "another").is_err());
    }
    #[test]
    fn private_project_setup_orders_actions_and_never_overwrites() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!(
            "kw-private-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        for reserved in ["build", "deps", "examples", "incremental"] {
            assert!(scaffold(&dir, reserved, |_, _, _| panic!()).is_err());
            assert!(!dir.join(reserved).exists());
        }
        let mut calls = Vec::new();
        let root = scaffold(&dir, "demo-app", |root, action, args| {
            calls.push(action.to_owned());
            if action == "prepare" {
                assert!(root.read_dir()?.next().is_none());
                return Ok(Value::String("a".repeat(32)));
            }
            assert_eq!(args[1], "--prepared");
            assert_eq!(args[2], "a".repeat(32));
            assert!(root.join("src/main.rs").is_file());
            assert!(fs::read_to_string(root.join("Cargo.toml"))?.contains("publish = false"));
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(calls, ["prepare", "start"]);
        assert!(scaffold(&dir, "demo-app", |_, _, _| panic!()).is_err());
        assert!(scaffold(&dir, "../escape", |_, _, _| panic!()).is_err());
        assert!(
            scaffold(&dir, "collision", |root, _, _| {
                fs::write(root.join("keep"), "user")?;
                Ok(Value::String("b".repeat(32)))
            })
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(dir.join("collision/keep")).unwrap(),
            "user"
        );
        fs::create_dir(root.join(".git")).unwrap();
        assert!(scaffold(&root, "nested", |_, _, _| panic!()).is_err());
        assert!(!root.join("nested").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_baseline_is_not_a_pass() {
        let status = format_status(
            &serde_json::json!({"baseline":false,"sources_changed":["README.md"],"handoff":false}),
        )
        .unwrap();
        assert!(status.contains("review needed") && status.contains("README.md"));
        assert!(format_status(&Value::Null).is_err());
    }
    #[test]
    #[ignore = "requires installed personal AI harness"]
    fn installed_status() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(inspect(&root, false).unwrap().contains("Harness"));
        let summary = gates(&root).unwrap();
        assert!(
            summary.contains("local scope records")
                && !summary.contains("Unexpected gate response")
        );
    }
}
