//! Read-only process inventory and an explicit loopback port reservation.
#[cfg(any(windows, test))]
use std::collections::BTreeSet;
#[cfg(unix)]
use std::io::Read;
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6, TcpListener, TcpStream},
    path::Path,
    process::Command,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub rss_bytes: Option<u64>,
    pub cpu_percent: Option<f32>,
    pub cwd_inside_project: bool,
    pub ports: Vec<u16>,
}

pub struct Reservation {
    listener: TcpListener,
    ipv6: Option<TcpListener>,
    port: u16,
}
#[cfg(unix)]
fn unsupported_ipv6(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::EAFNOSUPPORT)
}
#[cfg(windows)]
fn unsupported_ipv6(error: &io::Error) -> bool {
    error.raw_os_error() == Some(10047)
}
#[cfg(not(any(unix, windows)))]
fn unsupported_ipv6(_: &io::Error) -> bool {
    false
}
impl Reservation {
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn ipv6_reserved(&self) -> bool {
        self.ipv6.is_some()
    }
    pub fn release(self) {
        drop(self);
    }
    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }
}

pub fn reserve(port: u16) -> io::Result<Reservation> {
    if port != 0 && listener_ready(port)? {
        return Err(io::ErrorKind::AddrInUse.into());
    }
    let ipv6_available = match TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0)) {
        Ok(_) => true,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
            ) || unsupported_ipv6(&error) =>
        {
            false
        }
        Err(error) => return Err(error),
    };
    for attempt in 0..8 {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
        let chosen = listener.local_addr()?.port();
        if !ipv6_available {
            return Ok(Reservation {
                listener,
                ipv6: None,
                port: chosen,
            });
        }
        match TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, chosen, 0, 0)) {
            Ok(ipv6) => {
                return Ok(Reservation {
                    listener,
                    ipv6: Some(ipv6),
                    port: chosen,
                });
            }
            Err(_) if port == 0 && attempt < 7 => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "could not reserve one port on both loopback addresses",
    ))
}
pub fn available(port: u16) -> bool {
    reserve(port).is_ok()
}

pub fn suggest(start: u16) -> io::Result<Reservation> {
    if start == 0 {
        return reserve(0);
    }
    (start..=start.saturating_add(31))
        .find_map(|port| reserve(port).ok())
        .ok_or_else(|| io::Error::other("No free loopback port in the next 32 ports"))
}

fn probe_listener(mut connect: impl FnMut() -> io::Result<()>) -> io::Result<bool> {
    for attempt in 0..3 {
        match connect() {
            Ok(()) => return Ok(true),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) && attempt < 2 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::AddrNotAvailable
                        | io::ErrorKind::Unsupported
                ) || unsupported_ipv6(&error) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

pub fn listener_ready(port: u16) -> io::Result<bool> {
    if port == 0 {
        return Err(io::Error::other("Choose a nonzero service port"));
    }
    for address in [
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(),
        SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0).into(),
    ] {
        if probe_listener(|| {
            TcpStream::connect_timeout(&address, std::time::Duration::from_millis(150)).map(drop)
        })? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn wait_ready(port: u16, timeout: std::time::Duration) -> io::Result<bool> {
    let end = std::time::Instant::now() + timeout.min(std::time::Duration::from_secs(10));
    loop {
        if listener_ready(port)? {
            return Ok(true);
        }
        if std::time::Instant::now() >= end {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(unix)]
fn command(program: &str, args: &[&str]) -> io::Result<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let mut output = child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = output
            .by_ref()
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = send.send(result);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let bytes = receive
        .recv_timeout(
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .max(std::time::Duration::from_secs(1)),
        )
        .map_err(|_| io::ErrorKind::TimedOut)??;
    if !status.success() || bytes.len() > 8 * 1024 * 1024 {
        return Err(io::Error::other("process inventory unavailable"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
#[cfg(unix)]
fn lsof() -> Option<&'static str> {
    ["/usr/sbin/lsof", "/usr/bin/lsof", "/bin/lsof"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}
#[cfg(unix)]
fn parse_ps(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid = parts.next()?.parse().ok()?;
            let parent_pid = parts.next()?.parse().ok();
            let rss_kib: u64 = parts.next()?.parse().ok()?;
            let cpu = parts.next()?.parse().ok();
            let executable = parts.collect::<Vec<_>>().join(" ");
            let name = Path::new(&executable)
                .file_name()?
                .to_string_lossy()
                .into_owned();
            Some(Process {
                pid,
                parent_pid,
                name,
                rss_bytes: rss_kib.checked_mul(1024),
                cpu_percent: cpu,
                cwd_inside_project: false,
                ports: Vec::new(),
            })
        })
        .collect()
}
#[cfg(unix)]
fn parse_lsof(text: &str, root: &Path, processes: &mut [Process], cwd: bool) {
    let mut current = None;
    let positions: BTreeMap<u32, usize> = processes
        .iter()
        .enumerate()
        .map(|(i, p)| (p.pid, i))
        .collect();
    for line in text.lines() {
        if let Some(pid) = line
            .strip_prefix('p')
            .and_then(|value| value.parse::<u32>().ok())
        {
            current = positions.get(&pid).copied();
        } else if let Some(name) = line.strip_prefix('n')
            && let Some(i) = current
        {
            if cwd {
                processes[i].cwd_inside_project |= Path::new(name)
                    .canonicalize()
                    .is_ok_and(|path| path.starts_with(root));
            } else if let Some(port) = name
                .rsplit_once(':')
                .and_then(|(_, value)| value.parse::<u16>().ok())
            {
                processes[i].ports.push(port);
            }
        }
    }
    for process in processes {
        process.ports.sort_unstable();
        process.ports.dedup();
    }
}
#[cfg(unix)]
pub fn sample(root: &Path) -> io::Result<Vec<Process>> {
    let root = root.canonicalize()?;
    let ps = command(
        "/bin/ps",
        &[
            "-A", "-o", "pid=", "-o", "ppid=", "-o", "rss=", "-o", "%cpu=", "-o", "comm=",
        ],
    )?;
    let mut processes = parse_ps(&ps);
    if let Some(tool) = lsof() {
        if let Ok(output) = command(tool, &["-b", "-nP", "-d", "cwd", "-Fn"]) {
            parse_lsof(&output, &root, &mut processes, true);
        }
        if let Ok(output) = command(tool, &["-b", "-nP", "-iTCP", "-sTCP:LISTEN", "-Fn"]) {
            parse_lsof(&output, &root, &mut processes, false);
        }
    }
    processes.sort_by_key(|process| (!process.cwd_inside_project, process.pid));
    Ok(processes)
}

#[cfg(windows)]
fn parse_tasklist(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let fields = csv(line);
            if fields.len() < 5 {
                return None;
            }
            let pid = fields[1].parse().ok()?;
            let rss_kib: u64 = fields[4]
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()?;
            Some(Process {
                pid,
                parent_pid: None,
                name: fields[0].clone(),
                rss_bytes: rss_kib.checked_mul(1024),
                cpu_percent: None,
                cwd_inside_project: false,
                ports: Vec::new(),
            })
        })
        .collect()
}
#[cfg(windows)]
fn csv(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(std::mem::take(&mut value));
            }
            _ => value.push(ch),
        }
    }
    fields.push(value);
    fields
}
#[cfg(any(windows, test))]
fn parse_netstat(text: &str, processes: &mut [Process]) {
    let mut by_pid: BTreeMap<u32, BTreeSet<u16>> = BTreeMap::new();
    for line in text.lines() {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 5
            || parts[0] != "TCP"
            || !matches!(parts[2], "0.0.0.0:0" | "[::]:0" | "*:0")
        {
            continue;
        }
        let Some(port) = parts[1].rsplit_once(':').and_then(|(_, p)| p.parse().ok()) else {
            continue;
        };
        let Some(pid) = parts.last().and_then(|p| p.parse().ok()) else {
            continue;
        };
        by_pid.entry(pid).or_default().insert(port);
    }
    for process in processes {
        process.ports = by_pid
            .remove(&process.pid)
            .unwrap_or_default()
            .into_iter()
            .collect();
    }
}
#[cfg(windows)]
pub fn sample(root: &Path) -> io::Result<Vec<Process>> {
    root.canonicalize()?;
    let output = Command::new("tasklist.exe")
        .args(["/FO", "CSV", "/NH"])
        .output()?;
    if !output.status.success() || output.stdout.len() > 8 * 1024 * 1024 {
        return Err(io::Error::other("process inventory unavailable"));
    }
    let mut processes = parse_tasklist(&String::from_utf8_lossy(&output.stdout));
    let start = std::time::Instant::now();
    let before: BTreeMap<_, _> = processes
        .iter()
        .filter_map(|process| cpu_ticks(process.pid).map(|ticks| (process.pid, ticks)))
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(120));
    let elapsed = start.elapsed().as_secs_f64();
    for process in &mut processes {
        process.cpu_percent = before
            .get(&process.pid)
            .and_then(|first| cpu_ticks(process.pid).and_then(|last| last.checked_sub(*first)))
            .map(|ticks| (ticks as f64 / (elapsed * 10_000_000.0) * 100.0) as f32);
    }
    if let Ok(output) = Command::new("netstat.exe").args(["-ano"]).output()
        && output.status.success()
        && output.stdout.len() <= 8 * 1024 * 1024
    {
        parse_netstat(&String::from_utf8_lossy(&output.stdout), &mut processes);
    }
    processes.sort_by_key(|p| p.pid);
    Ok(processes)
}
#[cfg(windows)]
fn cpu_ticks(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    let count =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    count(kernel).checked_add(count(user))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_during_release_rechecks_the_same_listener() {
        let mut tries = 0;
        assert!(
            !probe_listener(|| {
                tries += 1;
                Err(if tries == 1 {
                    io::ErrorKind::ConnectionReset
                } else {
                    io::ErrorKind::ConnectionRefused
                }
                .into())
            })
            .unwrap()
        );
        assert_eq!(tries, 2);
        assert!(probe_listener(|| Err(io::ErrorKind::ConnectionReset.into())).is_err());
    }
    #[test]
    fn loopback_reservation_blocks_then_releases() {
        let held = reserve(0).unwrap();
        let port = held.port();
        assert_eq!(held.local_addr().unwrap().ip().to_string(), "127.0.0.1");
        assert!(!available(port));
        held.release();
        // A concurrently spawned child can briefly hold an inherited descriptor until exec.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match reserve(port) {
                Ok(reacquired) => {
                    assert_eq!(reacquired.port(), port);
                    break;
                }
                Err(e)
                    if e.kind() == io::ErrorKind::AddrInUse
                        && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("Could not reacquire loopback port {port}: {e}"),
            }
        }
        if let Ok(ipv6) = TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0)) {
            let port = ipv6.local_addr().unwrap().port();
            if TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).is_ok() {
                assert!(!available(port));
                assert!(reserve(port).is_err());
            }
        }
    }
    #[test]
    fn suggestion_and_readiness_stay_on_loopback() {
        let held = suggest(0).unwrap();
        let port = held.port();
        assert!(listener_ready(port).unwrap());
        assert!(wait_ready(port, std::time::Duration::from_millis(10)).unwrap());
        assert!(listener_ready(0).is_err());
        assert_ne!(suggest(port).unwrap().port(), port);
        held.release();
        let wildcard = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = wildcard.local_addr().unwrap().port();
        assert!(!available(port));
        if let Ok(ipv6) = TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0)) {
            assert!(listener_ready(ipv6.local_addr().unwrap().port()).unwrap());
        }
    }
    #[cfg(unix)]
    #[test]
    fn inventory_parses_only_executable_and_association_evidence() {
        let mut processes = parse_ps(
            " 42 1 128 2.5 /Applications/My App/bin/runner\n99 1 64 0.0 /usr/bin/python3\n",
        );
        assert_eq!(processes[0].name, "runner");
        assert_eq!(processes[0].rss_bytes, Some(131072));
        let root = std::env::temp_dir().canonicalize().unwrap();
        parse_lsof(
            &format!("p42\nn{}\np99\nn/outside\n", root.display()),
            &root,
            &mut processes,
            true,
        );
        assert!(processes[0].cwd_inside_project);
        assert!(!processes[1].cwd_inside_project);
        parse_lsof(
            "p42\nn127.0.0.1:3000\nn*:3000\np99\nn[::1]:8080\n",
            &root,
            &mut processes,
            false,
        );
        assert_eq!(processes[0].ports, [3000]);
        assert_eq!(processes[1].ports, [8080]);
    }
    #[test]
    fn windows_listener_parser_ignores_localized_state_label() {
        let mut processes = vec![Process {
            pid: 42,
            parent_pid: None,
            name: "server".into(),
            rss_bytes: None,
            cpu_percent: None,
            cwd_inside_project: false,
            ports: vec![],
        }];
        parse_netstat(
            "TCP    127.0.0.1:3000    0.0.0.0:0    ABHÖREN    42\nTCP    [::1]:8080    [::]:0    ABHÖREN    42\nTCP 127.0.0.1:3001 127.0.0.1:1 ESTABLISHED 42\n",
            &mut processes,
        );
        assert_eq!(processes[0].ports, [3000, 8080]);
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "reads local process metadata without arguments"]
    fn installed_process_inventory_includes_this_test() {
        let root = std::env::current_dir().unwrap();
        let rows = sample(&root).unwrap();
        let current = rows
            .iter()
            .find(|row| row.pid == std::process::id())
            .unwrap();
        assert!(current.rss_bytes.unwrap_or(0) > 0);
        assert!(!current.name.is_empty());
    }
}
