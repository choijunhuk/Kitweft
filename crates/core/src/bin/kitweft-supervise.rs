use kitweft_core::{session::ServiceGuard, supervisor, terminal::Terminal};
use std::{
    env,
    io::{self, Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

static STOP: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn interrupt(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}
#[cfg(windows)]
unsafe extern "system" fn interrupt(signal: u32) -> i32 {
    if signal == windows_sys::Win32::System::Console::CTRL_C_EVENT {
        STOP.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}
fn watch_interrupt() -> io::Result<()> {
    #[cfg(unix)]
    unsafe {
        if libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(windows)]
    unsafe {
        if windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(interrupt), 1) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
#[derive(Debug)]
struct Options {
    root: PathBuf,
    command: String,
    restarts: u8,
    idle: Option<Duration>,
}
fn options(args: &[String]) -> Result<Option<Options>, String> {
    if args.iter().any(|s| s == "--help" || s == "-h") {
        return Ok(None);
    }
    let mut root = None;
    let mut command = None;
    let mut restarts = 0;
    let mut idle = None;
    let mut run = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = Some(PathBuf::from(it.next().ok_or("--root needs a path")?)),
            "--command" => command = Some(it.next().ok_or("--command needs text")?.clone()),
            "--restarts" => {
                restarts = it
                    .next()
                    .ok_or("--restarts needs a number")?
                    .parse()
                    .map_err(|_| "Invalid restart count")?;
                if restarts > 3 {
                    return Err("At most 3 restarts".into());
                }
            }
            "--idle-seconds" => {
                let n: u64 = it
                    .next()
                    .ok_or("--idle-seconds needs a number")?
                    .parse()
                    .map_err(|_| "Invalid idle seconds")?;
                if !(1..=3600).contains(&n) {
                    return Err("Idle seconds must be 1–3600".into());
                }
                idle = Some(Duration::from_secs(n));
            }
            "--run" => run = true,
            _ => return Err(format!("Unknown option {arg}")),
        }
    }
    if !run {
        return Err("Explicit --run is required".into());
    }
    let command = command.ok_or("--command is required")?;
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        return Err("One foreground command is required".into());
    }
    Ok(Some(Options {
        root: root.ok_or("--root is required")?,
        command,
        restarts,
        idle,
    }))
}
fn command_from_stdin(input: &mut impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    input.take(4098).read_to_end(&mut bytes)?;
    if bytes.len() > 4097 {
        return Err(io::Error::other("Command exceeds 4096 bytes"));
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    let command = String::from_utf8(bytes).map_err(io::Error::other)?;
    if command.trim().is_empty() || command.len() > 4096 || command.chars().any(char::is_control) {
        return Err(io::Error::other("Expected one command line"));
    }
    Ok(command)
}
fn supervise(config: Options, output: impl Write, stop: &AtomicBool) -> io::Result<i32> {
    supervise_checked(config, output, stop, || Ok(()))
}
fn supervise_checked(
    config: Options,
    mut output: impl Write,
    stop: &AtomicBool,
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<i32> {
    let root = config.root.canonicalize()?;
    if stop.load(Ordering::SeqCst) {
        return Ok(130);
    }
    #[cfg(not(test))]
    let _guard = ServiceGuard::acquire(&root, &config.command)?;
    #[cfg(test)]
    let _guard = ServiceGuard::acquire_at(&root.join("locks"), &root, &config.command)?;
    #[cfg(not(test))]
    let mut lease =
        supervisor::RunLease::begin_at(&supervisor::local_dir()?, &root, &config.command)?;
    #[cfg(test)]
    let mut lease =
        supervisor::RunLease::begin_at(&root.join("supervisor"), &root, &config.command)?;
    writeln!(
        output,
        "supervisor id={} pid={}",
        lease.state().id,
        lease.state().pid
    )?;
    let mut heartbeat = Instant::now();
    for attempt in 0..=config.restarts {
        if stop.load(Ordering::SeqCst) || lease.tick()? {
            return Ok(130);
        }
        check()?;
        #[cfg(windows)]
        let mut terminal = Terminal::supervised(&root, &config.command)?;
        #[cfg(not(windows))]
        let mut terminal = Terminal::service(&root, 96, 12, &config.command)?;
        writeln!(
            output,
            "started pid={} attempt={}",
            terminal.pid(),
            attempt + 1
        )?;
        let mut activity = Instant::now();
        loop {
            if heartbeat.elapsed() >= Duration::from_secs(1) {
                if lease.tick()? {
                    terminal.stop()?;
                    writeln!(output, "cooperative-stop id={}", lease.state().id)?;
                    return Ok(130);
                }
                heartbeat = Instant::now();
            }
            if stop.load(Ordering::SeqCst) {
                terminal.stop()?;
                writeln!(output, "interrupted pid={}", terminal.pid())?;
                return Ok(130);
            }
            let bytes = terminal.read_available()?;
            if !bytes.is_empty() {
                activity = Instant::now();
                output.write_all(&bytes)?;
                output.flush()?;
            }
            if let Some(status) = terminal.try_wait()? {
                loop {
                    let tail = terminal.read_available()?;
                    if tail.is_empty() {
                        break;
                    }
                    output.write_all(&tail)?;
                }
                output.flush()?;
                writeln!(
                    output,
                    "exited pid={} code={:?}",
                    terminal.pid(),
                    status.code()
                )?;
                if status.success() {
                    return Ok(0);
                }
                if attempt == config.restarts {
                    return Ok(status.code().unwrap_or(1));
                }
                break;
            }
            if config.idle.is_some_and(|limit| activity.elapsed() >= limit) {
                terminal.stop()?;
                writeln!(output, "idle-stop pid={}", terminal.pid())?;
                return Ok(124);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    unreachable!()
}
fn main() -> io::Result<()> {
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    if let [mode, token] = args.as_slice()
        && mode == "--login-profile"
    {
        let grant = kitweft_core::profiles::login::approved(token)?;
        let options = Options {
            root: grant.profile.project.clone(),
            command: grant.profile.command.clone(),
            restarts: grant.restarts,
            idle: (grant.idle != 0).then(|| Duration::from_secs(grant.idle.into())),
        };
        watch_interrupt()?;
        let exit = supervise_checked(options, io::sink(), &STOP, || {
            let latest = kitweft_core::profiles::login::approved(token)?;
            if latest.profile != grant.profile {
                return Err(io::Error::other("Login profile changed"));
            }
            Ok(())
        })?;
        std::process::exit(exit);
    }
    if let Some(index) = args.iter().position(|arg| arg == "--command-stdin") {
        if !args.iter().any(|arg| arg == "--run") || args.iter().any(|arg| arg == "--command") {
            return Err(io::Error::other(
                "--command-stdin requires --run and no --command",
            ));
        }
        let command = command_from_stdin(&mut io::stdin().lock())?;
        args.splice(index..=index, ["--command".into(), command]);
    }
    if args.iter().any(|arg| arg == "--status" || arg == "--stop") {
        let mut mode = None;
        let mut root = None;
        let mut command = None;
        let mut identity = None;
        let mut fields = args.iter();
        while let Some(arg) = fields.next() {
            match arg.as_str() {
                "--status" if mode.is_none() => mode = Some("status"),
                "--stop" if mode.is_none() => mode = Some("stop"),
                "--root" => {
                    root = Some(PathBuf::from(
                        fields
                            .next()
                            .ok_or_else(|| io::Error::other("Root missing"))?,
                    ))
                }
                "--command" => {
                    command = Some(
                        fields
                            .next()
                            .ok_or_else(|| io::Error::other("Command missing"))?
                            .clone(),
                    )
                }
                "--identity" => {
                    identity = Some(
                        fields
                            .next()
                            .ok_or_else(|| io::Error::other("Identity missing"))?
                            .clone(),
                    )
                }
                _ => return Err(io::Error::other("Invalid status or stop options")),
            }
        }
        let root = root.ok_or_else(|| io::Error::other("Root required"))?;
        let command = command.ok_or_else(|| io::Error::other("Command required"))?;
        let dir = supervisor::local_dir()?;
        match mode {
            Some("status") if identity.is_none() => {
                match supervisor::status_at(&dir, &root, &command)? {
                    Some(state) => println!(
                        "id={} pid={} started_ms={} heartbeat_ms={} running={} heartbeat_fresh={}",
                        state.id,
                        state.pid,
                        state.started_ms,
                        state.heartbeat_ms,
                        state.running,
                        state.heartbeat_fresh
                    ),
                    None => println!("not found"),
                }
                return Ok(());
            }
            Some("stop") => {
                let id = identity
                    .ok_or_else(|| io::Error::other("Identity required for cooperative stop"))?;
                println!(
                    "{}",
                    if supervisor::stop_at(&dir, &root, &command, &id)? {
                        "stop requested"
                    } else {
                        "no matching live run"
                    }
                );
                return Ok(());
            }
            _ => return Err(io::Error::other("Invalid status or stop options")),
        }
    }
    match options(&args).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))? {
        None => {
            println!(
                "Usage: kitweft-supervise --root PROJECT --command-stdin --run [--restarts 0..3] [--idle-seconds 1..3600]\n       kitweft-supervise --root PROJECT --command 'foreground command' --status\n       kitweft-supervise --root PROJECT --command 'foreground command' --stop --identity ID"
            );
            Ok(())
        }
        Some(config) => {
            watch_interrupt()?;
            std::process::exit(supervise(config, io::stdout(), &STOP)?)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn withdrawn_approval_stops_before_restart() {
        let root = env::temp_dir().join(format!("kw-withdraw-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut checks = 0;
        let config = Options {
            root: root.clone(),
            command: "exit 1".into(),
            restarts: 3,
            idle: None,
        };
        let mut log = Vec::new();
        let result = supervise_checked(config, &mut log, &AtomicBool::new(false), || {
            checks += 1;
            if checks > 1 {
                return Err(io::Error::other("withdrawn"));
            }
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "withdrawn");
        assert_eq!(
            String::from_utf8(log)
                .unwrap()
                .matches("started pid=")
                .count(),
            1
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn stop_between_attempts_prevents_a_second_launch() {
        struct Request {
            root: PathBuf,
            output: Vec<u8>,
            requested: bool,
        }
        impl Write for Request {
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.output.extend_from_slice(bytes);
                if !self.requested && String::from_utf8_lossy(&self.output).contains("exited pid=")
                {
                    let dir = self.root.join("supervisor");
                    let state = supervisor::status_at(&dir, &self.root, "exit 1")?.unwrap();
                    self.requested = supervisor::stop_at(&dir, &self.root, "exit 1", &state.id)?;
                }
                Ok(bytes.len())
            }
        }
        let root = env::temp_dir().join(format!("kw-stop-restart-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut request = Request {
            root: root.clone(),
            output: vec![],
            requested: false,
        };
        let config = Options {
            root: root.clone(),
            command: "exit 1".into(),
            restarts: 1,
            idle: None,
        };
        assert_eq!(
            supervise(config, &mut request, &AtomicBool::new(false)).unwrap(),
            130
        );
        assert!(request.requested);
        assert_eq!(
            String::from_utf8_lossy(&request.output)
                .matches("started pid=")
                .count(),
            1
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn requires_explicit_run_and_bounded_policy() {
        assert_eq!(
            command_from_stdin(&mut &b"echo ok\n"[..]).unwrap(),
            "echo ok"
        );
        assert!(command_from_stdin(&mut &b"echo a\necho b\n"[..]).is_err());
        assert!(command_from_stdin(&mut &b" "[..]).is_err());
        assert!(command_from_stdin(&mut &vec![b'x'; 4097][..]).is_err());
        assert!(
            options(&[
                "--root".into(),
                ".".into(),
                "--command".into(),
                "true".into()
            ])
            .is_err()
        );
        assert!(
            options(&[
                "--root".into(),
                ".".into(),
                "--command".into(),
                "true".into(),
                "--run".into(),
                "--restarts".into(),
                "4".into()
            ])
            .is_err()
        );
    }
    #[test]
    fn reports_owned_pid_and_exit() {
        let root = env::temp_dir().join(format!("kitweft-supervise-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let config = Options {
            root: root.clone(),
            command: "echo done".into(),
            restarts: 0,
            idle: None,
        };
        let mut output = Vec::new();
        assert_eq!(
            supervise(config, &mut output, &AtomicBool::new(false)).unwrap(),
            0
        );
        let text = String::from_utf8(output).unwrap();
        assert!(
            text.contains("started pid=") && text.contains("exited pid=") && text.contains("done"),
            "{text:?}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn restart_count_is_bounded_and_idle_stop_releases_lock() {
        let root = env::temp_dir().join(format!("kitweft-supervise-policy-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut output = Vec::new();
        let failed = Options {
            root: root.clone(),
            command: "exit 7".into(),
            restarts: 1,
            idle: None,
        };
        assert_eq!(
            supervise(failed, &mut output, &AtomicBool::new(false)).unwrap(),
            7
        );
        assert_eq!(
            String::from_utf8_lossy(&output)
                .matches("started pid=")
                .count(),
            2
        );
        output.clear();
        let idle = Options {
            root: root.clone(),
            command: if cfg!(windows) {
                "ping -n 6 127.0.0.1 >NUL"
            } else {
                "sleep 5"
            }
            .into(),
            restarts: 0,
            idle: Some(Duration::from_secs(1)),
        };
        assert_eq!(
            supervise(idle, &mut output, &AtomicBool::new(false)).unwrap(),
            124
        );
        assert!(String::from_utf8_lossy(&output).contains("idle-stop pid="));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn cancelled_before_start_never_spawns() {
        let root = env::temp_dir().join(format!("kitweft-supervise-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let config = Options {
            root: root.clone(),
            command: "exit 1".into(),
            restarts: 1,
            idle: None,
        };
        let mut output = Vec::new();
        assert_eq!(
            supervise(config, &mut output, &AtomicBool::new(true)).unwrap(),
            130
        );
        assert!(output.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
