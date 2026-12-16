use std::io;
use std::path::Path;
#[cfg(not(windows))]
use std::process::ExitStatus;

#[cfg(any(unix, windows))]
#[derive(Clone)]
pub(crate) struct InputScope {
    root: std::path::PathBuf,
    remote: bool,
    #[cfg(unix)]
    identity: (u64, u64),
}

#[cfg(any(unix, windows))]
impl InputScope {
    pub(crate) fn new(root: &Path, remote: bool) -> io::Result<Self> {
        let root = root.canonicalize()?;
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            let meta = root.metadata()?;
            (meta.dev(), meta.ino())
        };
        let scope = Self {
            root,
            remote,
            #[cfg(unix)]
            identity,
        };
        scope.check()?;
        Ok(scope)
    }

    pub(crate) fn check_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        // Preserve local interrupt after revocation. Never exempt a line containing extra bytes.
        if !self.remote && bytes == [3] {
            return Ok(());
        }
        self.check()
    }

    fn check(&self) -> io::Result<()> {
        if self.root.canonicalize()? != self.root {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Terminal workspace changed",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = self.root.metadata()?;
            if (meta.dev(), meta.ino()) != self.identity {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Terminal directory was replaced",
                ));
            }
        }
        if self.remote {
            crate::ssh::check(&self.root)
        } else {
            crate::policy::check(&self.root, crate::policy::Action::Shell)
        }
    }
}

/// Only used to defer cleanup. Never signal a group after its leader was reaped.
#[cfg(unix)]
pub(crate) fn group_present(pid: u32) -> io::Result<bool> {
    group_members(pid, false)
}

#[cfg(unix)]
fn group_members(pid: u32, _exclude_leader: bool) -> io::Result<bool> {
    if pid <= 1 || pid > i32::MAX as u32 {
        return Err(io::Error::other("Invalid service group"));
    }
    #[cfg(target_os = "macos")]
    {
        let mut members = [0_i32; 16];
        // SAFETY: libproc writes at most the supplied number of bytes into a pid_t buffer.
        let count = unsafe {
            libc::proc_listpgrppids(
                pid as i32,
                members.as_mut_ptr().cast(),
                std::mem::size_of_val(&members) as i32,
            )
        };
        if count >= 0 {
            return Ok(members
                .iter()
                .any(|&id| id > 0 && (!_exclude_leader || id != pid as i32)));
        }
    }
    #[cfg(not(target_os = "macos"))]
    // SAFETY: signal zero checks for a group without changing any process.
    if unsafe { libc::kill(-(pid as i32), 0) } == 0 {
        return Ok(true);
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(err)
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    pub struct Terminal {
        pub shell_name: &'static str,
        scope: InputScope,
        partial_input: bool,
        persistent: bool,
        master: Option<File>,
        pending: Vec<u8>,
        final_output: Vec<u8>,
        service: bool,
        reaped: bool,
        child: Child,
    }

    fn flush_pending(out: &mut impl Write, pending: &mut Vec<u8>) -> io::Result<()> {
        while !pending.is_empty() {
            match out.write(pending) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => {
                    pending.drain(..count);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn tmux(root: &Path) -> io::Result<Command> {
        use std::os::unix::fs::MetadataExt;
        let exe = [
            "/opt/homebrew/bin/tmux",
            "/usr/local/bin/tmux",
            "/usr/bin/tmux",
            "/bin/tmux",
        ]
        .into_iter()
        .filter_map(|path| Path::new(path).canonicalize().ok())
        .find(|path| path.is_file() && !path.starts_with(root))
        .ok_or_else(|| io::Error::other("Install tmux to use persistent shells"))?;
        let meta = root.metadata()?;
        let socket = format!(
            "kw-{:x}-{:x}-{:x}",
            meta.dev(),
            meta.ino(),
            crate::usage::project_id(root)
        );
        let mut cmd = Command::new(exe);
        cmd.env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("TMUX_TMPDIR")
            .env("SHELL", "/bin/sh")
            .args(["-u", "-L", &socket, "-f", "/dev/null"]);
        if ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|key| std::env::var_os(key).is_none())
        {
            cmd.env(
                "LC_CTYPE",
                if cfg!(target_os = "macos") {
                    "en_US.UTF-8"
                } else {
                    "C.UTF-8"
                },
            );
        }
        Ok(cmd)
    }

    impl Terminal {
        pub fn open(root: &Path, cols: u16, rows: u16) -> io::Result<Self> {
            Self::launch(root, cols, rows, None, &[], None, None)
        }

        pub fn service(root: &Path, cols: u16, rows: u16, command: &str) -> io::Result<Self> {
            if command.trim().is_empty() || command.chars().any(char::is_control) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected one foreground command",
                ));
            }
            Self::launch(root, cols, rows, Some(command), &[], None, None)
        }

        pub(crate) fn private_service(
            root: &Path,
            cols: u16,
            rows: u16,
            script: &str,
            env: &[(String, crate::vault::Secret)],
        ) -> io::Result<Self> {
            crate::policy::check(root, crate::policy::Action::Secret)?;
            if env.is_empty() || script.trim().is_empty() || script.chars().any(char::is_control) {
                return Err(io::Error::other(
                    "Expected a protected service and approved bindings",
                ));
            }
            Self::launch(root, cols, rows, Some(script), env, None, None)
        }
        pub(crate) fn remote(
            root: &Path,
            cols: u16,
            rows: u16,
            review: &crate::ssh::Review,
        ) -> io::Result<Self> {
            crate::ssh::check(root)?;
            Self::launch(root, cols, rows, None, &[], Some(review), None)
        }
        pub fn persistent(root: &Path, cols: u16, rows: u16, reattach: bool) -> io::Result<Self> {
            let root = root.canonicalize()?;
            let mut cmd = tmux(&root)?;
            if reattach {
                cmd.args(["attach-session", "-E", "-t", "=workspace"]);
            } else {
                cmd.args([
                    "new-session",
                    "-A",
                    "-E",
                    "-s",
                    "workspace",
                    "/bin/sh",
                    "-i",
                ]);
            }
            cmd.args([";", "set-option", "-t", "=workspace", "status", "off"]);
            Self::launch(&root, cols, rows, None, &[], None, Some(cmd))
        }

        fn launch(
            root: &Path,
            cols: u16,
            rows: u16,
            service: Option<&str>,
            env: &[(String, crate::vault::Secret)],
            remote: Option<&crate::ssh::Review>,
            mux: Option<Command>,
        ) -> io::Result<Self> {
            let scope = InputScope::new(root, remote.is_some())?;
            let root = scope.root.as_path();
            if cols == 0 || rows == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "terminal dimensions must be positive",
                ));
            }
            if !root.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "terminal working directory does not exist",
                ));
            }
            let interactive = env.is_empty();
            let (master, stdin, stdout, stderr) = if interactive {
                let mut master_fd = -1;
                let mut slave_fd = -1;
                let mut size = libc::winsize {
                    ws_row: rows,
                    ws_col: cols,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                // SAFETY: openpty writes two owned descriptors and reads the initialized size.
                if unsafe {
                    libc::openpty(
                        &mut master_fd,
                        &mut slave_fd,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        &raw mut size,
                    )
                } != 0
                {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: successful openpty returned unique, owned descriptors.
                let master = unsafe { File::from_raw_fd(master_fd) };
                let slave = unsafe { File::from_raw_fd(slave_fd) };
                for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
                    // SAFETY: both descriptors are owned until spawn and only stdio is inherited.
                    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                // SAFETY: fcntl operates on this owned PTY descriptor.
                let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
                if flags < 0
                    || unsafe {
                        libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
                    } < 0
                {
                    return Err(io::Error::last_os_error());
                }
                (
                    Some(master),
                    Stdio::from(slave.try_clone()?),
                    Stdio::from(slave.try_clone()?),
                    Stdio::from(slave),
                )
            } else {
                (None, Stdio::null(), Stdio::null(), Stdio::null())
            };
            let persistent = mux.is_some();
            // Services and remote sessions must retain their reviewed launch contract.
            let shell_name = if !persistent && remote.is_none() && service.is_none() {
                crate::layout::Program::Shell.load(root)?
            } else {
                "sh"
            };
            let mut command = if let Some(mux) = mux {
                mux
            } else if let Some(ssh) = remote {
                Command::new(ssh.executable())
            } else {
                match shell_name {
                    "sh" => Command::new("/bin/sh"),
                    "bash" => {
                        let mut cmd = Command::new("/bin/bash");
                        cmd.args(["--noprofile", "--norc"]);
                        cmd
                    }
                    "zsh" => {
                        let mut cmd = Command::new("/bin/zsh");
                        cmd.arg("-f");
                        cmd
                    }
                    _ => return Err(io::Error::other("Unsupported shell")),
                }
            };
            if !interactive {
                command.env_clear();
                for key in [
                    "PATH",
                    "HOME",
                    "USER",
                    "TMPDIR",
                    "LANG",
                    "LC_ALL",
                    "CARGO_HOME",
                    "RUSTUP_HOME",
                    "JAVA_HOME",
                    "VIRTUAL_ENV",
                    "PYENV_ROOT",
                    "NVM_DIR",
                ] {
                    if let Some(value) = std::env::var_os(key) {
                        command.env(key, value);
                    }
                }
            }
            use std::os::unix::ffi::OsStrExt;
            for (key, value) in env {
                command.env(key, std::ffi::OsStr::from_bytes(value.bytes()));
            }
            if let Some(ssh) = remote {
                command.env_clear().env("PATH", "/usr/bin:/bin");
                for key in ["HOME", "USER", "LANG", "LC_CTYPE", "SSH_AUTH_SOCK"] {
                    if let Some(value) = std::env::var_os(key) {
                        command.env(key, value);
                    }
                }
                command
                    .args(ssh.arguments())
                    .env("SSH_ASKPASS_REQUIRE", "never")
                    .env_remove("SSH_ASKPASS");
            } else if let Some(script) = service {
                command.args(["-c", script]);
            } else if !persistent {
                command.arg("-i");
            }
            command
                .current_dir(root)
                .stdin(stdin)
                .stdout(stdout)
                .stderr(stderr)
                .env("TERM", if persistent { "xterm-256color" } else { "dumb" })
                .env("HISTFILE", "/dev/null")
                .env_remove("ENV");
            // SAFETY: only async-signal-safe libc calls run between fork and exec.
            unsafe {
                command.pre_exec(move || {
                    if libc::setsid() < 0
                        || (interactive && libc::ioctl(0, libc::TIOCSCTTY as libc::c_ulong, 0) < 0)
                    {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command.spawn()?;
            Ok(Self {
                master,
                child,
                shell_name,
                pending: Vec::new(),
                final_output: Vec::new(),
                service: service.is_some(),
                scope,
                partial_input: false,
                persistent,
                reaped: false,
            })
        }

        pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.scope
                .check_bytes(bytes)
                .inspect_err(|_| self.pending.clear())?;
            if self.partial_input && self.pending.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "Previous command interrupted during delivery. Reopen the shell.",
                ));
            }
            if self.master.is_none() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if !self.pending.is_empty() || bytes.len() > 4096 {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Previous input is still pending or input too long",
                ));
            }
            self.pending.extend_from_slice(bytes);
            // The queue owns the command now. A later write failure must not replay a prefix.
            Ok(())
        }

        pub fn interrupt(&mut self) -> io::Result<()> {
            self.pending.clear();
            self.partial_input = false;
            if self.scope.remote || self.persistent {
                return self.write(&[3]);
            }
            if self.poll_leader()?.is_some() {
                return Ok(());
            }
            let fd = self
                .master
                .as_ref()
                .ok_or(io::ErrorKind::BrokenPipe)?
                .as_raw_fd();
            // SAFETY: identify the foreground job on this terminal and verify its session.
            let group = unsafe { libc::tcgetpgrp(fd) };
            if group > 1 && unsafe { libc::getsid(group) } == self.child.id() as i32 {
                // SAFETY: signal only this session's foreground group.
                if unsafe { libc::kill(-group, libc::SIGINT) } == 0 {
                    return Ok(());
                }
            }
            self.write(&[3])
        }

        pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
            if cols == 0 || rows == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "terminal dimensions must be positive",
                ));
            }
            let size = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let Some(master) = &self.master else {
                return Ok(());
            };
            // SAFETY: TIOCSWINSZ reads a valid winsize and changes only this PTY.
            if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn read_available(&mut self) -> io::Result<Vec<u8>> {
            if !self.final_output.is_empty() {
                return Ok(std::mem::take(&mut self.final_output));
            }
            if !self.pending.is_empty() {
                self.scope
                    .check_bytes(&self.pending)
                    .inspect_err(|_| self.pending.clear())?;
                let Some(master) = &mut self.master else {
                    return Ok(Vec::new());
                };
                let before = self.pending.len();
                let result = flush_pending(master, &mut self.pending);
                // Never concatenate a new line with a prefix already delivered before revocation.
                self.partial_input =
                    !self.pending.is_empty() && (self.partial_input || self.pending.len() < before);
                result?;
            }
            self.drain_output()
        }

        fn drain_output(&mut self) -> io::Result<Vec<u8>> {
            let Some(master) = &self.master else {
                return Ok(Vec::new());
            };
            let mut output = Vec::new();
            let mut buffer = [0u8; 8192];
            while output.len() < 64 * 1024 {
                // SAFETY: read receives a writable buffer and valid owned descriptor.
                let size = unsafe {
                    libc::read(
                        master.as_raw_fd(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len().min(64 * 1024 - output.len()),
                    )
                };
                if size > 0 {
                    output.extend_from_slice(&buffer[..size as usize]);
                } else if size == 0 {
                    break;
                } else {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.raw_os_error() == Some(libc::EIO)
                    {
                        break;
                    }
                    return Err(error);
                }
            }
            Ok(output)
        }

        pub fn pid(&self) -> u32 {
            self.child.id()
        }

        fn poll_leader(&mut self) -> io::Result<Option<ExitStatus>> {
            // Keep the leader's PID reserved while a member of its service group is still alive.
            #[cfg(target_os = "macos")]
            if self.service && !self.reaped && group_members(self.pid(), true)? {
                return Ok(None);
            }
            let status = self.child.try_wait()?;
            self.reaped |= status.is_some();
            Ok(status)
        }

        pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            let status = self.poll_leader()?;
            if self.service && status.is_some() && group_present(self.pid())? {
                return Ok(None);
            }
            Ok(status)
        }

        fn keep_final_output(&mut self) {
            if let Ok(bytes) = self.drain_output() {
                // Keep the most recent 64 KiB, including the process exit message.
                let discard = (self.final_output.len() + bytes.len()).saturating_sub(64 * 1024);
                self.final_output.drain(..discard);
                self.final_output.extend_from_slice(&bytes);
            }
        }

        fn confirm_exit_after_signal_error(&mut self, error: io::Error) -> io::Result<()> {
            // macOS can deny signals while an owned group leader is exiting but not yet waitable.
            let deadline = Instant::now() + Duration::from_millis(300);
            loop {
                self.keep_final_output();
                if self.try_wait()?.is_some() {
                    return Ok(());
                }
                if !cfg!(target_os = "macos")
                    || !matches!(error.raw_os_error(), Some(libc::EPERM | libc::ESRCH))
                    || Instant::now() >= deadline
                {
                    return Err(error);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        }

        pub fn stop(&mut self) -> io::Result<()> {
            self.pending.clear();
            if self.poll_leader()?.is_some() {
                if self.service && group_present(self.pid())? {
                    return Err(io::Error::other(
                        "Group leader exited. Waiting for remaining service processes.",
                    ));
                }
                return Ok(());
            }
            self.keep_final_output();
            let group = -(self.child.id() as i32);
            // Keep the group leader unreaped until the last signal. Otherwise the OS
            // may reuse the PID while a descendant still holds the service's port.
            let first = if self.service {
                libc::SIGTERM
            } else {
                libc::SIGHUP
            };
            // SAFETY: setsid established the private group before exec.
            if unsafe { libc::kill(group, first) } < 0 {
                return self.confirm_exit_after_signal_error(io::Error::last_os_error());
            }
            if self.service {
                let deadline = Instant::now() + Duration::from_millis(500);
                while Instant::now() < deadline {
                    self.keep_final_output();
                    std::thread::sleep(Duration::from_millis(5));
                }
            } else {
                let deadline = Instant::now() + Duration::from_millis(40);
                while Instant::now() < deadline {
                    if self.poll_leader()?.is_some() {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            // SAFETY: no other thread can reap this owned child during stop.
            if unsafe { libc::kill(group, libc::SIGKILL) } < 0 {
                return self.confirm_exit_after_signal_error(io::Error::last_os_error());
            }
            // A PTY slave can wait for its last output to drain during exit.
            let deadline = Instant::now() + Duration::from_millis(300);
            loop {
                self.keep_final_output();
                if self.child.try_wait()?.is_some() {
                    self.reaped = true;
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Terminal exit not yet confirmed",
                    ));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            if self.stop().is_err() && !self.reaped {
                let pid = self.pid() as libc::pid_t;
                // Drop closes the master. Only this unreaped child is ours to wait for.
                let _ = std::thread::Builder::new()
                    .name("pty-reap".into())
                    .spawn(move || {
                        // SAFETY: no other owner can wait on this Child after drop.
                        while unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) } < 0
                            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                        {
                        }
                    });
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn read_until(term: &mut Terminal, marker: &str) -> String {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut output = Vec::new();
            while Instant::now() < deadline {
                output.extend(term.read_available().unwrap());
                let text = String::from_utf8_lossy(&output);
                if text.contains(marker) {
                    return text.into_owned();
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!(
                "missing marker {marker}: {}",
                String::from_utf8_lossy(&output)
            );
        }

        #[test]
        fn partial_write_resumes_without_replaying_prefix() {
            struct Short(Vec<u8>, usize);
            impl Write for Short {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    if self.1 == 0 {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    let n = buf.len().min(self.1);
                    self.0.extend_from_slice(&buf[..n]);
                    self.1 -= n;
                    Ok(n)
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            let mut out = Short(vec![], 3);
            let mut pending = b"printf hello\n".to_vec();
            flush_pending(&mut out, &mut pending).unwrap();
            assert_eq!(pending, b"ntf hello\n");
            out.1 = 100;
            flush_pending(&mut out, &mut pending).unwrap();
            assert_eq!(out.0, b"printf hello\n");
            assert!(pending.is_empty());
        }

        #[test]
        fn cwd_resize_interrupt_and_exit() {
            let path = std::env::temp_dir().join(format!("kitweft-pty-{}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            let path = path.canonicalize().unwrap();
            let mut term = Terminal::open(&path, 80, 24).unwrap();
            term.write(b"pwd; printf '__%s__\\n' CWD\n").unwrap();
            let output = read_until(&mut term, "__CWD__");
            assert!(output.contains(path.to_str().unwrap()), "{output}");
            term.resize(101, 37).unwrap();
            term.write(b"stty size; printf '__%s__\\n' SIZE\n").unwrap();
            let output = read_until(&mut term, "__SIZE__");
            assert!(output.contains("37 101"), "{output}");
            term.write(b"printf '__%s__\\n' READY; sleep 10\n").unwrap();
            read_until(&mut term, "__READY__");
            std::thread::sleep(Duration::from_millis(100));
            // Simulate the suffix left after a nonblocking partial write.
            term.pending.extend_from_slice(b"suffix");
            term.partial_input = true;
            term.interrupt().unwrap();
            assert!(term.pending.is_empty() && !term.partial_input);
            term.write(b"printf '__%s__\\n' AFTER_INTERRUPT\nexit\n")
                .unwrap();
            read_until(&mut term, "__AFTER_INTERRUPT__");
            let deadline = Instant::now() + Duration::from_secs(5);
            while term.try_wait().unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(term.try_wait().unwrap().is_some());
            std::fs::remove_dir_all(path).unwrap();
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn exited_leader_keeps_group_owned_until_stop() {
            let mut service = Terminal::service(
                Path::new("/tmp"),
                90,
                10,
                r#"trap '' HUP; sleep 8 & echo WAITING; exit 0"#,
            )
            .unwrap();
            read_until(&mut service, "WAITING");
            std::thread::sleep(Duration::from_millis(100));
            assert!(service.try_wait().unwrap().is_none());
            assert!(!service.reaped);
            service.stop().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while service.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            service.stop().unwrap();
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn service_reports_own_port_and_releases_it_on_stop() {
            use std::net::TcpListener;
            let other = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut service=Terminal::service(Path::new("/tmp"),90,10,
                r#"exec python3 -u -c 'import socket,time;s=socket.socket();s.bind(("127.0.0.1",0));s.listen();print("READY",s.getsockname()[1]);time.sleep(30)'"#).unwrap();
            let text = read_until(&mut service, "READY");
            let port: u16 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
            assert_eq!(
                super::super::listening_ports(service.pid()).unwrap(),
                vec![port]
            );
            service.stop().unwrap();
            assert!(service.try_wait().unwrap().is_some());
            assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
            assert!(TcpListener::bind(other.local_addr().unwrap()).is_err());
        }

        #[test]
        fn captures_failed_service_log_and_status() {
            let mut service = Terminal::service(
                Path::new("/tmp"),
                90,
                10,
                "printf 'failed service' >&2; exit 7",
            )
            .unwrap();
            read_until(&mut service, "failed service");
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(status) = service.try_wait().unwrap() {
                    assert_eq!(status.code(), Some(7));
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        #[cfg(target_os = "macos")]
        #[test]
        fn stop_releases_port_owned_by_child_ignoring_hangup() {
            use std::net::TcpListener;
            let mut service = Terminal::service(Path::new("/tmp"),90,10,
                r#"python3 -u -c 'import signal,socket,time;signal.signal(signal.SIGHUP,signal.SIG_IGN);s=socket.socket();s.bind(("127.0.0.1",0));s.listen();print("CHILD",s.getsockname()[1]);time.sleep(4)' & wait"#).unwrap();
            let raw = read_until(&mut service, "CHILD");
            let port: u16 = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
            assert_eq!(
                super::super::listening_ports(service.pid()).unwrap(),
                vec![port]
            );
            service.stop().unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            while TcpListener::bind(("127.0.0.1", port)).is_err() {
                assert!(
                    Instant::now() < deadline,
                    "child still owns port after stop"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        #[test]
        fn uneven_output_respects_each_read_limit_without_losing_the_tail() {
            let mut service = Terminal::service(
                Path::new("/tmp"),
                80,
                24,
                "printf abc; head -c 150000 /dev/zero | tr '\\000' x; printf END",
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut all = Vec::new();
            while !all.ends_with(b"END") {
                assert!(Instant::now() < deadline, "received {} bytes", all.len());
                let bytes = service.read_available().unwrap();
                assert!(bytes.len() <= 64 * 1024);
                all.extend(bytes);
                std::thread::sleep(Duration::from_millis(3));
            }
            assert_eq!(all.len(), 150006);
            assert!(all.starts_with(b"abc"));
            assert!(all[3..150003].iter().all(|b| *b == b'x'));
        }

        #[test]
        fn stopping_service_preserves_the_exit_message_once() {
            let mut service = Terminal::service(
                Path::new("/tmp"),
                80,
                24,
                "trap 'echo FINAL_LINE; exit 0' TERM; echo READY; read -r line",
            )
            .unwrap();
            read_until(&mut service, "READY");
            service.stop().unwrap();
            let tail = String::from_utf8_lossy(&service.read_available().unwrap()).into_owned();
            assert_eq!(tail.matches("FINAL_LINE").count(), 1, "{tail}");
            assert!(service.read_available().unwrap().is_empty());
        }

        #[test]
        #[ignore = "requires installed tmux and a local PTY"]
        fn persistent_shell_rejoins_same_process_without_replaying() {
            let root = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("kw persistent shell {}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            struct Cleanup(std::path::PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = tmux(&self.0).unwrap().arg("kill-server").output();
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(root.clone());
            let wait = |shell: &mut Terminal, file: &str| {
                let until = Instant::now() + Duration::from_secs(5);
                let mut bytes = vec![];
                while !root.join(file).exists() {
                    bytes.extend(shell.read_available().unwrap());
                    assert!(
                        Instant::now() < until,
                        "{}",
                        String::from_utf8_lossy(&bytes)
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            let mut first = Terminal::persistent(&root, 100, 28, false).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            first
                .write(b"export KW_STATE=kept; echo $$ >> original\r")
                .unwrap();
            wait(&mut first, "original");
            first.stop().unwrap();
            drop(first);
            let mut second = Terminal::persistent(&root, 100, 28, true).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            second
                .write(b"test \"$KW_STATE\" = kept && echo $$ > resumed\r")
                .unwrap();
            wait(&mut second, "resumed");
            assert_eq!(
                std::fs::read(root.join("original")).unwrap(),
                std::fs::read(root.join("resumed")).unwrap()
            );
            second.write(b"exit\r").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while second.try_wait().unwrap().is_none() {
                second.read_available().unwrap();
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(20));
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut missing = Terminal::persistent(&root, 100, 28, true).unwrap();
            loop {
                if let Some(status) = missing.try_wait().unwrap() {
                    assert!(!status.success());
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        #[test]
        fn closing_new_shells_never_waits_for_undrained_prompts() {
            for _ in 0..8 {
                let mut first = Terminal::open(Path::new("/tmp"), 80, 24).unwrap();
                let second = Terminal::open(Path::new("/tmp"), 80, 24).unwrap();
                first.write(b"echo SHOULD_NOT_RUN\n").unwrap();
                let before = Instant::now();
                first.stop().unwrap();
                assert!(first.pending.is_empty());
                assert!(
                    !String::from_utf8_lossy(&first.read_available().unwrap())
                        .contains("SHOULD_NOT_RUN")
                );
                drop(second);
                assert!(before.elapsed() < Duration::from_secs(2));
            }
        }

        #[test]
        fn signal_failure_needs_an_observed_exit() {
            let mut term = Terminal::service(
                Path::new("/tmp"),
                80,
                24,
                "echo READY; read -r line; echo FINISHED",
            )
            .unwrap();
            read_until(&mut term, "READY");
            let error = term
                .confirm_exit_after_signal_error(io::Error::from_raw_os_error(libc::EPERM))
                .unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EPERM));
            assert!(term.try_wait().unwrap().is_none());
            term.write(b"finish\n").unwrap();
            read_until(&mut term, "FINISHED");
            let deadline = Instant::now() + Duration::from_secs(5);
            while term.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            term.confirm_exit_after_signal_error(io::Error::from_raw_os_error(libc::ESRCH))
                .unwrap();
        }

        #[test]
        fn stop_only_own_shell() {
            let mut term = Terminal::open(Path::new("/tmp"), 80, 24).unwrap();
            assert!(term.try_wait().unwrap().is_none());
            term.stop().unwrap();
            assert!(term.try_wait().unwrap().is_some());
        }
    }
}

#[cfg(windows)]
pub use crate::conpty::Terminal;
#[cfg(unix)]
pub use unix::Terminal;

#[cfg(not(any(unix, windows)))]
pub struct Terminal {
    pub shell_name: &'static str,
}
#[cfg(not(any(unix, windows)))]
impl Terminal {
    pub(crate) fn remote(_: &Path, _: u16, _: u16, _: &crate::ssh::Review) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(not(any(unix, windows)))]
impl Terminal {
    pub fn service(_: &Path, _: u16, _: u16, _: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn open(_: &Path, _: u16, _: u16) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PTY is not implemented for this platform",
        ))
    }
    pub fn interrupt(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn resize(&mut self, _: u16, _: u16) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn read_available(&mut self) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn pid(&self) -> u32 {
        0
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn stop(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
/// Return listening TCP ports for an app-owned process group. Never use a port as kill authority.
pub fn listening_ports(group: u32) -> io::Result<Vec<u16>> {
    if group <= 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let tool = ["/usr/sbin/lsof", "/usr/bin/lsof", "/bin/lsof"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "lsof unavailable"))?;
    let output = std::process::Command::new(tool)
        .args([
            "-nP",
            "-a",
            "-g",
            &group.to_string(),
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fn",
        ])
        .output()?;
    if !output.status.success() && !(output.status.code() == Some(1) && output.stderr.is_empty()) {
        return Err(io::Error::other("Could not inspect TCP ports"));
    }
    let mut ports = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix('n')?.rsplit_once(':')?.1.parse::<u16>().ok())
        .collect::<Vec<_>>();
    ports.sort_unstable();
    ports.dedup();
    Ok(ports)
}
