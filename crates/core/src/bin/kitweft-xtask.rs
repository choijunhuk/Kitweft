//! Developer commands. Desktop launches require the explicit measure subcommand.
#[path = "kitweft-xtask/docs.rs"]
mod docs;
#[path = "kitweft-xtask/licenses.rs"]
mod licenses;
#[path = "common/machine.rs"]
mod machine;
#[path = "kitweft-xtask/manifest.rs"]
mod manifest;
#[path = "kitweft-xtask/measure.rs"]
mod measure;
#[path = "kitweft-xtask/package.rs"]
mod package;
use serde_json::Value;
use std::{
    env, fs, io,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn check() -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    docs::check(root)?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let jobs = env::var_os("CARGO_BUILD_JOBS").unwrap_or_else(|| "3".into());
    let steps: &[&[&str]] = &[
        &["fmt", "--all", "--check"],
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
        &[
            "test",
            "--workspace",
            "--locked",
            "--lib",
            "--bins",
            "--test",
            "git_filters",
            "--test",
            "mission_providers",
            "--test",
            "parallel_mission",
            "--test",
            "workspace",
            "--test",
            "policy",
        ],
        &["build", "--locked", "--workspace"],
    ];
    for args in steps {
        eprintln!("cargo {}", args.join(" "));
        let status = Command::new(&cargo)
            .current_dir(root)
            .env("CARGO_BUILD_JOBS", &jobs)
            .args(*args)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("{} failed ({status})", args[0])));
        }
    }
    Ok(())
}

fn model_schema(data: &Value) -> bool {
    let kind = &data["properties"]["model"]["type"];
    kind == "string"
        || kind
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == "string"))
}
fn verify_schema(root: &Path) -> io::Result<()> {
    let requests: Value = serde_json::from_slice(&fs::read(root.join("ServerRequest.json"))?)?;
    let body = requests.to_string();
    for event in [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
    ] {
        if !body.contains(&format!("\"{event}\"")) {
            return Err(io::Error::other(format!("Missing {event}")));
        }
    }
    let names = [
        "ThreadStartParams.json",
        "ThreadStartResponse.json",
        "TurnStartParams.json",
    ];
    let mut found = [false; 3];
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(entry.path());
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            if let Some(i) = names.iter().position(|name| entry.file_name() == *name) {
                if !model_schema(&serde_json::from_slice(&fs::read(entry.path())?)?) {
                    return Err(io::Error::other(format!(
                        "No string model field in {}",
                        names[i]
                    )));
                }
                found[i] = true;
            }
        }
    }
    if !found.iter().all(|v| *v) {
        return Err(io::Error::other("Missing Codex model schemas"));
    }
    Ok(())
}
fn codex(dir: &Path) -> io::Result<()> {
    let mut child = Command::new("codex")
        .current_dir(dir)
        .args(["app-server", "generate-json-schema", "--out"])
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(Some(s)) => return Err(io::Error::other(format!("Schema generation failed ({s})"))),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(other
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::TimedOut.into()));
            }
        }
    }
    verify_schema(dir)
}
#[cfg(unix)]
fn terminal(root: &Path) -> io::Result<()> {
    let mut term = kitweft_core::terminal::Terminal::service(
        root,
        80,
        24,
        "read -r msg; printf 'REPLY:%s:' \"$msg\"; stty size; sleep 10",
    )?;
    term.resize(101, 37)?;
    term.write(b"hello\n")?;
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        output.extend(term.read_available()?);
        if String::from_utf8_lossy(&output).contains("REPLY:hello:37 101") {
            break;
        }
        if Instant::now() > deadline || output.len() > 65536 || term.try_wait()?.is_some() {
            return Err(io::Error::other("PTY response or resize missing"));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    term.stop()?;
    println!("PASS PTY input, resize and termination");
    Ok(())
}

fn runtime() -> io::Result<()> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let dir = env::temp_dir()
        .canonicalize()?
        .join(format!("kitweft-probe-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = (|| {
        #[cfg(unix)]
        terminal(&dir)?;
        #[cfg(not(unix))]
        println!("NOT_RUN POSIX PTY on this platform");
        codex(&dir)?;
        println!("PASS installed Codex approval and model schemas");
        Ok(())
    })();
    let cleanup = fs::remove_dir_all(dir);
    result.and(cleanup)
}
fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let action = args.next();
    if action.as_deref() == Some(std::ffi::OsStr::new("measure")) {
        return measure::run(args);
    }
    if let Some(mode @ ("package" | "macos-dev")) = action.as_deref().and_then(|s| s.to_str()) {
        return package::run(mode, args.collect());
    }
    match (action.as_deref().and_then(|s| s.to_str()), args.next()) {
        (Some("manifest"), Some(manager)) => manifest::run(&manager, args.collect()),
        (Some("verify-package"), Some(path)) if args.next().is_none() => {
            package::verify(Path::new(&path))
        }
        (Some("docs"), None) => docs::check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")),
        (Some("licenses"), None) => licenses::run(),
        (Some("check"), None) => check(),
        (Some("runtime"), None) => runtime(),
        _ => Err(io::Error::other(
            "Usage: cargo xtask check | docs | runtime | manifest MANAGER OWNER/REPO INDEX ARCHIVES NEW_DIR | licenses | measure | verify-package ARCHIVE | package [OUTPUT] | macos-dev [--universal]",
        )),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_missing_or_non_string_model() {
        for kind in [
            serde_json::json!("string"),
            serde_json::json!(["string", "null"]),
        ] {
            assert!(model_schema(
                &serde_json::json!({"properties":{"model":{"type":kind}}})
            ));
        }
        assert!(!model_schema(&Value::Null));
        assert!(!model_schema(
            &serde_json::json!({"properties":{"model":{"type":["integer","null"]}}})
        ));
    }
}
