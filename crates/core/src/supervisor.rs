//! Cooperative local supervisor identity. Never signals a PID read from disk.
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}
fn now() -> io::Result<u128> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis())
}
fn paths(dir: &Path, root: &Path, command: &str) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
    if command.trim().is_empty() || command.chars().any(char::is_control) || command.len() > 4096 {
        return Err(io::Error::other("Invalid service identity"));
    }
    let root = root.canonicalize()?;
    let key = format!(
        "{:016x}-{:016x}",
        hash(root.as_os_str().as_encoded_bytes()),
        hash(command.trim().as_bytes())
    );
    Ok((
        dir.join(format!("{key}.lock")),
        dir.join(format!("{key}.json")),
        dir.join(format!("{key}.stop")),
    ))
}
fn private_dir(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute()
        || dir
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(io::Error::other(
            "Supervisor directory must be absolute and not linked",
        ));
    }
    if !dir.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(dir)?;
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("Invalid supervisor directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("Supervisor directory must be private"));
        }
    }
    Ok(())
}
fn read(path: &Path) -> io::Result<Option<Value>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > 4096 {
        return Err(io::Error::other("Invalid supervisor record"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(io::Error::other("Supervisor record too large"));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}
fn write(path: &Path, value: &Value) -> io::Result<()> {
    let temp = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        serde_json::to_writer(&mut file, value)?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
#[derive(Clone, Debug)]
pub struct State {
    pub id: String,
    pub pid: u32,
    pub started_ms: u128,
    pub heartbeat_ms: u128,
    pub running: bool,
    pub heartbeat_fresh: bool,
}
fn state(value: Value, running: bool) -> io::Result<State> {
    let id = value["id"]
        .as_str()
        .filter(|s| {
            s.len() <= 80 && !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        })
        .ok_or_else(|| io::Error::other("Invalid run identity"))?;
    let heartbeat_ms = value["heartbeat_ms"]
        .as_u64()
        .ok_or_else(|| io::Error::other("Invalid heartbeat"))? as u128;
    let current = now()?;
    Ok(State {
        id: id.into(),
        pid: value["pid"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| io::Error::other("Invalid run PID"))?,
        started_ms: value["started_ms"]
            .as_u64()
            .ok_or_else(|| io::Error::other("Invalid start timestamp"))?
            as u128,
        heartbeat_ms,
        running,
        heartbeat_fresh: running && current >= heartbeat_ms && current - heartbeat_ms <= 5_000,
    })
}
fn held(lock: &Path) -> io::Result<bool> {
    match lock.symlink_metadata() {
        Ok(meta) if !meta.is_file() => return Err(io::Error::other("Invalid supervisor lock")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
        _ => {}
    }
    let file = match fs::OpenOptions::new().read(true).write(true).open(lock) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}
/// Point-in-time inventory only. Never expose commands or authorize actions by PID.
#[derive(Default)]
pub struct Inventory {
    pub runs: Vec<(State, Vec<String>)>,
    pub invalid: usize,
    pub invalid_profiles: usize,
}

pub fn discover(root: &Path) -> io::Result<Inventory> {
    let dir = match local_dir() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Inventory::default()),
        result => result?,
    };
    let listing = crate::profiles::Store::open(root)?.list()?;
    let mut inventory = discover_at(&dir, root, &listing.profiles)?;
    inventory.invalid_profiles = listing.invalid.len();
    Ok(inventory)
}

fn discover_at(
    dir: &Path,
    root: &Path,
    profiles: &[crate::profiles::Profile],
) -> io::Result<Inventory> {
    let mut inventory = Inventory::default();
    if !dir.try_exists()? {
        return Ok(inventory);
    }
    private_dir(dir)?;
    let root = root.canonicalize()?;
    let prefix = format!("{:016x}-", hash(root.as_os_str().as_encoded_bytes()));
    let mut names = std::collections::HashMap::<PathBuf, Vec<String>>::new();
    for p in profiles.iter().filter(|p| p.project == root) {
        let (_, record, _) = paths(dir, &root, &p.command)?;
        names.entry(record).or_default().push(p.name.clone());
    }
    let mut inspected = 0;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(key) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        inspected += 1;
        if inspected > 4096 {
            return Err(io::Error::other(
                "Too many supervisor records for this project",
            ));
        }
        if key.len() != 16
            || !key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            inventory.invalid += 1;
            continue;
        }
        let run = read(&path).and_then(|v| {
            v.map(|v| state(v, held(&path.with_extension("lock"))?))
                .transpose()
        });
        match run {
            Ok(Some(run)) => inventory
                .runs
                .push((run, names.remove(&path).unwrap_or_default())),
            Ok(None) => (),
            Err(_) => inventory.invalid += 1,
        }
    }
    inventory.runs.sort_by(|a, b| {
        b.0.started_ms
            .cmp(&a.0.started_ms)
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    Ok(inventory)
}

pub fn status_at(dir: &Path, root: &Path, command: &str) -> io::Result<Option<State>> {
    let (lock, record, _) = paths(dir, root, command)?;
    let Some(value) = read(&record)? else {
        return Ok(None);
    };
    Ok(Some(state(value, held(&lock)?)?))
}
pub fn stop_at(dir: &Path, root: &Path, command: &str, id: &str) -> io::Result<bool> {
    let (lock, record, request) = paths(dir, root, command)?;
    if !held(&lock)? {
        return Ok(false);
    }
    let Some(current) = read(&record)? else {
        return Ok(false);
    };
    let current = state(current, true)?;
    if current.id != id || !current.heartbeat_fresh {
        return Ok(false);
    }
    write(&request, &json!({"id":id}))?;
    Ok(true)
}
pub struct RunLease {
    _lock: fs::File,
    record: PathBuf,
    request: PathBuf,
    state: State,
}
impl RunLease {
    pub fn begin_at(dir: &Path, root: &Path, command: &str) -> io::Result<Self> {
        private_dir(dir)?;
        let (lock, record, request) = paths(dir, root, command)?;
        if [lock.as_path(), record.as_path(), request.as_path()]
            .iter()
            .any(|p| {
                p.symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
            })
        {
            return Err(io::Error::other("Supervisor record is linked"));
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)?;
        let mut locked = false;
        for _ in 0..20 {
            match file.try_lock() {
                Ok(()) => {
                    locked = true;
                    break;
                }
                Err(fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        if !locked {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Service already supervised",
            ));
        }
        if record.exists() {
            fs::remove_file(&record)?;
        }
        let started_ms = now()?;
        let id = format!(
            "{:x}-{:x}-{:x}",
            started_ms,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let state = State {
            id,
            pid: std::process::id(),
            started_ms,
            heartbeat_ms: started_ms,
            running: true,
            heartbeat_fresh: true,
        };
        if request.exists() {
            fs::remove_file(&request)?;
        }
        write(
            &record,
            &json!({"id":state.id,"pid":state.pid,"started_ms":state.started_ms,"heartbeat_ms":state.heartbeat_ms}),
        )?;
        Ok(Self {
            _lock: file,
            record,
            request,
            state,
        })
    }
    pub fn state(&self) -> &State {
        &self.state
    }
    pub fn tick(&mut self) -> io::Result<bool> {
        if read(&self.request)?.is_some_and(|value| value["id"] == self.state.id) {
            return Ok(true);
        }
        self.state.heartbeat_ms = now()?;
        write(
            &self.record,
            &json!({"id":self.state.id,"pid":self.state.pid,"started_ms":self.state.started_ms,"heartbeat_ms":self.state.heartbeat_ms}),
        )?;
        Ok(false)
    }
}
impl Drop for RunLease {
    fn drop(&mut self) {
        if read(&self.record)
            .ok()
            .flatten()
            .is_some_and(|v| v["id"] == self.state.id)
        {
            let _ = fs::remove_file(&self.record);
        }
        let _ = fs::remove_file(&self.request);
        let _ = self._lock.unlock();
    }
}
pub fn local_dir() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::other("User home unavailable"))?;
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err(io::Error::other("User home must be absolute"));
    }
    let base = home.join(".kitweft");
    if !base.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("App settings directory unavailable"));
    }
    Ok(base.join("supervisor"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discover_project_runs_without_replaying_or_exposing_commands() {
        let root = std::env::temp_dir().join(format!("kw-inventory-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let dir = root.join("leases");
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        assert!(discover_at(&dir, &root, &[]).unwrap().runs.is_empty());
        assert!(!dir.exists());
        let a = RunLease::begin_at(&dir, &root, "private command").unwrap();
        let b = RunLease::begin_at(&dir, &other, "private command").unwrap();
        let profile = crate::profiles::Profile {
            name: "build".into(),
            project: root.clone(),
            command: "private command".into(),
            required_free_tcp_port: None,
        };
        #[cfg(unix)]
        {
            let alias = other.join("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            assert_eq!(
                discover_at(&dir, &alias, &[]).unwrap().runs[0].0.id,
                a.state().id
            );
            fs::remove_file(alias).unwrap();
        }
        let inv = discover_at(&dir, &root, &[profile]).unwrap();
        assert_eq!(inv.runs.len(), 1);
        assert_eq!(inv.runs[0].1, ["build"]);
        assert!(inv.runs[0].0.heartbeat_fresh);
        assert_eq!(inv.runs[0].0.id, a.state().id);
        let bad = paths(&dir, &root, "damaged").unwrap().1;
        fs::write(&bad, b"{").unwrap();
        let inv = discover_at(&dir, &root, &[]).unwrap();
        assert_eq!(inv.invalid, 1);
        assert!(inv.runs[0].1.is_empty());
        let record = a.record.clone();
        let bytes = fs::read(&record).unwrap();
        drop(a);
        fs::write(record, bytes).unwrap();
        let inv = discover_at(&dir, &root, &[]).unwrap();
        assert!(!inv.runs[0].0.running && !inv.runs[0].0.heartbeat_fresh);
        drop(b);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn identity_and_cooperative_stop_never_signal_unowned_pid() {
        let root = std::env::temp_dir().join(format!("kw-supervisor-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("private");
        let mut run = RunLease::begin_at(&dir, &root, "synthetic command").unwrap();
        let current = status_at(&dir, &root, "synthetic command")
            .unwrap()
            .unwrap();
        assert_eq!(current.id, run.state().id);
        assert_eq!(current.pid, std::process::id());
        assert!(!stop_at(&dir, &root, "synthetic command", "wrong-id").unwrap());
        write(&run.record, &json!({"id":current.id,"pid":current.pid,"started_ms":current.started_ms,"heartbeat_ms":1})).unwrap();
        assert!(!stop_at(&dir, &root, "synthetic command", &current.id).unwrap());
        assert!(!run.tick().unwrap());
        assert!(stop_at(&dir, &root, "synthetic command", &current.id).unwrap());
        assert!(run.tick().unwrap());
        let raw = fs::read_to_string(&run.record).unwrap();
        assert!(!raw.contains("synthetic command"));
        drop(run);
        assert!(
            status_at(&dir, &root, "synthetic command")
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }
}
