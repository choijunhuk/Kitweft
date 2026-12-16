//! Start only the companion packaged alongside Kitweft. No shell command in argv.
use crate::{
    policy,
    profiles::{Profile, Store},
    supervisor::{self, State},
};
use std::{
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn launch(
    helper: &Path,
    profile: &Profile,
    restarts: u8,
    idle: u16,
) -> io::Result<std::process::Child> {
    if restarts > 3
        || idle > 3600
        || profile.command.len() > 4096
        || profile.command.trim().is_empty()
        || profile.command.chars().any(char::is_control)
    {
        return Err(io::Error::other("Invalid supervisor command or limits"));
    }
    if !helper.is_absolute() || !helper.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Supervisor companion unavailable"));
    }
    let mut cmd = Command::new(helper);
    cmd.arg("--root").arg(&profile.project).args([
        "--command-stdin",
        "--run",
        "--restarts",
        &restarts.to_string(),
    ]);
    if idle != 0 {
        cmd.args(["--idle-seconds", &idle.to_string()]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Err(e) = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(profile.command.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok(child)
}

pub fn status(profile: &Profile) -> io::Result<Option<State>> {
    supervisor::status_at(
        &supervisor::local_dir()?,
        &profile.project,
        &profile.command,
    )
}

pub fn start(profile: &Profile, restarts: u8, idle: u16) -> io::Result<State> {
    let helper = std::env::current_exe()?
        .with_file_name(format!("kitweft-supervise{}", std::env::consts::EXE_SUFFIX));
    if Store::open(&profile.project)?.get(&profile.name)? != *profile {
        return Err(io::Error::other("Profile changed. Review again"));
    }
    policy::check(&profile.project, policy::Action::Shell)?;
    profile.check_preconditions()?;
    if status(profile)?.is_some_and(|s| s.running) {
        return Err(io::Error::other("Already supervised. Check status"));
    }
    let mut child = launch(&helper, profile, restarts, idle)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let result = loop {
        match child.try_wait() {
            Ok(None) => (),
            Ok(Some(exit)) => {
                return Err(io::Error::other(format!(
                    "Supervisor exited during startup ({exit})"
                )));
            }
            Err(e) => break Err(e),
        }
        if let Ok(Some(state)) = status(profile)
            && state.running
            && state.heartbeat_fresh
            && state.pid == child.id()
        {
            break Ok(state);
        }
        if Instant::now() >= deadline {
            break Err(io::Error::other(
                "Startup uncertain. Check supervisor status before retrying",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    result
}

pub fn stop(profile: &Profile, id: &str) -> io::Result<bool> {
    if !status(profile)?.is_some_and(|s| s.running && s.heartbeat_fresh && s.id == id) {
        return Ok(false);
    }
    supervisor::stop_at(
        &supervisor::local_dir()?,
        &profile.project,
        &profile.command,
        id,
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn companion_receives_only_reviewed_stdin_and_bounded_limits() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = std::env::temp_dir().join(format!("kw-companion-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let helper = root.join("helper");
        fs::write(
            &helper,
            r#"#!/bin/sh
printf '%s' "$*" > "$2/args"
cat > "$2/text"
"#,
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let p = Profile {
            name: "test".into(),
            project: root.clone(),
            command: "echo local-only".into(),
            required_free_tcp_port: None,
        };
        assert!(launch(&helper, &p, 4, 0).is_err());
        assert!(launch(&helper, &p, 0, 3601).is_err());
        assert!(!root.join("args").exists());
        assert!(
            launch(&helper, &p, 2, 30)
                .unwrap()
                .wait()
                .unwrap()
                .success()
        );
        assert_eq!(fs::read_to_string(root.join("text")).unwrap(), p.command);
        let args = fs::read_to_string(root.join("args")).unwrap();
        assert!(!args.contains("local-only"));
        assert!(args.ends_with("--command-stdin --run --restarts 2 --idle-seconds 30"));
        fs::remove_dir_all(root).unwrap();
    }
}
