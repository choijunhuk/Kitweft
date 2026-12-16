//! Explicit connections to known POSIX hosts. Never persist or replay terminal input.
use crate::{
    policy::{self, Action},
    terminal::Terminal,
};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    root: PathBuf,
    executable: PathBuf,
    destination: String,
    port: u16,
    directory: String,
}

fn valid_destination(value: &str) -> bool {
    let Some((login, host)) = value.split_once('@') else {
        return false;
    };
    let atom = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    };
    !login.is_empty()
        && login.len() <= 64
        && login.split('.').all(atom)
        && !host.is_empty()
        && host.len() <= 253
        && (host.parse::<std::net::Ipv6Addr>().is_ok()
            || host
                .split('.')
                .all(|s| s.len() <= 63 && atom(s) && !s.ends_with('-')))
}
fn valid_directory(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 1024
        && path
            .chars()
            .all(|c| c.is_alphanumeric() || "/ ._-".contains(c))
        && !path.split('/').any(|s| matches!(s, "." | ".."))
}
fn port_number(port: &str) -> Option<u16> {
    if port.is_empty() {
        return Some(22);
    }
    if !port.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    port.parse().ok().filter(|n| *n > 0)
}
pub(crate) fn check(root: &Path) -> io::Result<()> {
    for action in [Action::Shell, Action::RemoteShell, Action::Transfer] {
        policy::check(root, action)?;
    }
    Ok(())
}
impl Review {
    pub fn prepare(
        root: &Path,
        destination: &str,
        port: &str,
        directory: &str,
    ) -> io::Result<Self> {
        if !valid_destination(destination) || !valid_directory(directory) {
            return Err(io::Error::other(
                "Enter user@host and an absolute POSIX folder using letters, digits, spaces, dots, hyphens or underscores",
            ));
        }
        let port =
            port_number(port).ok_or_else(|| io::Error::other("Enter a port from 1 to 65535"))?;
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::other("Workspace unavailable"));
        }
        check(&root)?;
        #[cfg(windows)]
        let path = PathBuf::from(
            std::env::var_os("SystemRoot")
                .ok_or_else(|| io::Error::other("SystemRoot unavailable"))?,
        )
        .join("System32/OpenSSH/ssh.exe");
        #[cfg(not(windows))]
        let path = PathBuf::from("/usr/bin/ssh");
        if !path.is_absolute() {
            return Err(io::Error::other("Missing system SSH client"));
        }
        let executable = path
            .canonicalize()
            .map_err(|_| io::Error::other("Install the system OpenSSH client first"))?;
        if !executable.is_file() || executable.starts_with(&root) {
            return Err(io::Error::other(
                "Use a system SSH client outside the workspace",
            ));
        }
        Ok(Self {
            root,
            executable,
            destination: destination.into(),
            port,
            directory: directory.into(),
        })
    }
    pub fn matches(&self, destination: &str, port: &str, directory: &str) -> bool {
        self.destination == destination
            && Some(self.port) == port_number(port)
            && self.directory == directory
    }
    pub fn label(&self) -> String {
        format!(
            "SSH · {} · {} · {}",
            self.destination, self.port, self.directory
        )
    }
    pub fn open(&self, root: &Path, cols: u16, rows: u16) -> io::Result<Terminal> {
        let latest = Self::prepare(
            root,
            &self.destination,
            &self.port.to_string(),
            &self.directory,
        )?;
        if self != &latest {
            return Err(io::Error::other("Connection changed. Review again."));
        }
        Terminal::remote(&self.root, cols, rows, self)
    }
    pub(crate) fn executable(&self) -> &Path {
        &self.executable
    }
    pub(crate) fn arguments(&self) -> Vec<String> {
        let mut args = [
            "-F",
            "none",
            "-S",
            "none",
            "-tt",
            "-a",
            "-x",
            "-e",
            "none",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=2",
            "-p",
        ]
        .map(str::to_owned)
        .to_vec();
        args.extend([
            self.port.to_string(),
            "--".into(),
            self.destination.clone(),
            format!("cd '{}' && exec sh -i", self.directory),
        ]);
        args
    }
    #[cfg(any(windows, test))]
    pub(crate) fn windows_line(&self) -> String {
        // Input validation excludes double quotes and backslashes in every variable argument.
        let mut line = String::from("ssh.exe");
        for arg in self.arguments() {
            line.push_str(&format!(" \"{arg}\""));
        }
        line
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn terminal_passes_literal_target_and_emits_no_local_shell_commands() {
        use std::{
            fs,
            os::unix::fs::PermissionsExt,
            time::{Duration, Instant},
        };
        let dir = std::env::temp_dir().join(format!("kw-ssh-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let executable = root.join("fake client");
        fs::write(
            &executable,
            r#"#!/bin/sh
test "$SSH_ASKPASS_REQUIRE" = never || exit 1
test -z "$KITWEFT_PARENT_SENTINEL" || exit 2
for arg in "$@"; do printf 'arg=[%s]\n' "$arg"; done
IFS= read -r input
test "$input" = fixture || exit 3
printf 'fixture accepted\n'
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let plan = Review {
            root: root.clone(),
            executable,
            destination: "dev@fixture.invalid".into(),
            port: 2222,
            directory: "/projects/한 글".into(),
        };
        let mut session = Terminal::remote(&root, 90, 24, &plan).unwrap();
        session.write(b"fixture\n").unwrap();
        let mut output = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            output.extend(session.read_available().unwrap());
            if let Some(exit) = session.try_wait().unwrap() {
                output.extend(session.read_available().unwrap());
                assert!(exit.success(), "{exit}");
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("arg=[dev@fixture.invalid]"));
        assert!(output.contains("arg=[cd '/projects/한 글' && exec sh -i]"));
        assert!(output.contains("fixture accepted"));
        assert!(!root.join("projects").exists());
        fs::remove_dir_all(&root).unwrap();
    }
    use super::*;
    #[test]
    fn endpoint_and_path_are_not_shell_fragments() {
        for name in [
            "-oProxyCommand=x",
            "user@host -L",
            "user@host@other",
            "name:pass@example.com",
            "user@-host",
            "user@a..b",
            "user@host\n",
        ] {
            assert!(!valid_destination(name));
        }
        assert!(valid_destination("dev.user@build-1.example"));
        assert!(valid_destination("dev@::1"));
        for path in [
            "../repo",
            "/a/../b",
            "/a'b",
            "/a\"b",
            "/a;echo",
            "/home/$USER",
            "/a\r",
            "/x\\z",
        ] {
            assert!(!valid_directory(path));
        }
        for port in ["0", "-1", "65536", "+1", "22 -X"] {
            assert!(port_number(port).is_none());
        }
        let plan = Review {
            root: "project".into(),
            executable: "ssh.exe".into(),
            destination: "dev@localhost".into(),
            port: 22,
            directory: "/srv/한 글".into(),
        };
        assert!(plan.matches("dev@localhost", "", "/srv/한 글"));
        assert!(!plan.matches("dev@localhost", "2222", "/srv/한 글"));
        assert!(
            plan.windows_line()
                .ends_with("\"cd '/srv/한 글' && exec sh -i\"")
        );
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "requires system OpenSSH; prints effective configuration without connecting"]
    fn system_openssh_accepts_the_reviewed_options() {
        let plan =
            Review::prepare(&std::env::temp_dir(), "dev@localhost", "2222", "/tmp/한 글").unwrap();
        let output = std::process::Command::new(plan.executable())
            .arg("-G")
            .args(plan.arguments())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        for setting in [
            "user dev",
            "hostname localhost",
            "port 2222",
            "batchmode yes",
            "stricthostkeychecking true",
            "forwardagent no",
            "forwardx11 no",
            "clearallforwardings yes",
            "updatehostkeys false",
        ] {
            assert!(
                text.lines().any(|line| line == setting),
                "missing {setting}"
            );
        }
    }
}
