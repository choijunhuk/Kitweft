//! User-reviewed ordered service starts. Earlier services are never stopped implicitly.
use crate::{
    background, monitor,
    profiles::{Profile, Store},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct Step {
    pub profile: Profile,
    pub port: u16,
}
pub struct Review {
    pub project: PathBuf,
    pub steps: Vec<Step>,
    store: Store,
}
pub struct Started {
    pub name: String,
    pub id: String,
    pub port: u16,
}
pub struct Report {
    pub started: Vec<Started>,
    pub failed: Option<String>,
}
#[derive(Clone)]
pub struct RunState {
    pub id: String,
    pub pid: u32,
    pub running: bool,
    pub fresh: bool,
}
pub trait Probe {
    fn available(&mut self, port: u16) -> io::Result<()>;
    fn status(&mut self, profile: &Profile) -> io::Result<Option<RunState>>;
    fn start(&mut self, profile: &Profile) -> io::Result<RunState>;
    fn ready(&mut self, port: u16) -> bool;
    fn owned(&mut self, root: &Path, pid: u32, port: u16) -> io::Result<bool>;
}
pub struct System;
impl Probe for System {
    fn available(&mut self, port: u16) -> io::Result<()> {
        drop(monitor::reserve(port)?);
        Ok(())
    }
    fn status(&mut self, profile: &Profile) -> io::Result<Option<RunState>> {
        Ok(background::status(profile)?.map(|s| RunState {
            id: s.id,
            pid: s.pid,
            running: s.running,
            fresh: s.heartbeat_fresh,
        }))
    }
    fn start(&mut self, profile: &Profile) -> io::Result<RunState> {
        let s = background::start(profile, 0, 0)?;
        Ok(RunState {
            id: s.id,
            pid: s.pid,
            running: s.running,
            fresh: s.heartbeat_fresh,
        })
    }
    fn ready(&mut self, port: u16) -> bool {
        [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]
        .into_iter()
        .any(|ip| {
            TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(100))
                .is_ok()
        })
    }
    fn owned(&mut self, root: &Path, pid: u32, port: u16) -> io::Result<bool> {
        let items = monitor::sample(root)?;
        let parents = items
            .iter()
            .map(|p| (p.pid, p.parent_pid))
            .collect::<HashMap<_, _>>();
        for process in items.iter().filter(|p| p.ports.contains(&port)) {
            let mut current = Some(process.pid);
            let mut seen = HashSet::new();
            for _ in 0..64 {
                let Some(at) = current else { break };
                if at == pid {
                    return Ok(true);
                }
                if !seen.insert(at) {
                    break;
                }
                current = parents.get(&at).copied().flatten();
            }
        }
        Ok(false)
    }
}
impl Review {
    pub fn plan(project: &Path, selected: &[(String, u16)]) -> io::Result<Self> {
        let store = Store::open(project)?;
        Self::plan_store(project, selected, store)
    }
    fn plan_store(project: &Path, selected: &[(String, u16)], store: Store) -> io::Result<Self> {
        let project = project.canonicalize()?;
        if selected.is_empty() || selected.len() > 8 {
            return Err(io::Error::other("Select 1 to 8 saved service profiles"));
        }
        let mut names = HashSet::new();
        let mut ports = HashSet::new();
        let mut steps = Vec::new();
        for (name, port) in selected {
            if *port == 0 || !names.insert(name.clone()) || !ports.insert(*port) {
                return Err(io::Error::other(
                    "Each service and port must be unique and nonzero",
                ));
            }
            let profile = store.get(name)?;
            if profile.project != project || profile.required_free_tcp_port != Some(*port) {
                return Err(io::Error::other(
                    "Use the readiness port saved in the project profile",
                ));
            }
            steps.push(Step {
                profile,
                port: *port,
            });
        }
        Ok(Self {
            project,
            steps,
            store,
        })
    }
    pub fn run(&self) -> Report {
        self.run_with(&mut System, 60)
    }
    pub fn run_with<P: Probe>(&self, probe: &mut P, max_polls: u8) -> Report {
        let mut report = Report {
            started: Vec::new(),
            failed: None,
        };
        let fail = |report: &mut Report, message: String| {
            report.failed = Some(message);
        };
        if max_polls == 0 {
            fail(&mut report, "Readiness deadline missing".into());
            return report;
        }
        let store = &self.store;
        for step in &self.steps {
            if !store
                .get(&step.profile.name)
                .is_ok_and(|p| p == step.profile)
            {
                fail(
                    &mut report,
                    format!("{} changed since review", step.profile.name),
                );
                return report;
            }
            match probe.status(&step.profile) {
                Ok(Some(s)) if s.running => {
                    fail(
                        &mut report,
                        format!("{} already supervised", step.profile.name),
                    );
                    return report;
                }
                Err(e) => {
                    fail(&mut report, e.to_string());
                    return report;
                }
                _ => {}
            }
            if let Err(e) = probe.available(step.port) {
                fail(&mut report, format!("Port {} is occupied: {e}", step.port));
                return report;
            }
        }
        for step in &self.steps {
            if !store
                .get(&step.profile.name)
                .is_ok_and(|p| p == step.profile)
            {
                fail(
                    &mut report,
                    format!("{} changed since review", step.profile.name),
                );
                break;
            }
            if let Err(e) = probe.available(step.port) {
                fail(
                    &mut report,
                    format!("Port {} became occupied: {e}", step.port),
                );
                break;
            }
            let state = match probe.start(&step.profile) {
                Ok(s) => s,
                Err(e) => {
                    fail(
                        &mut report,
                        format!("{} failed to start: {e}", step.profile.name),
                    );
                    break;
                }
            };
            report.started.push(Started {
                name: step.profile.name.clone(),
                id: state.id.clone(),
                port: step.port,
            });
            let deadline = Instant::now() + Duration::from_millis(max_polls as u64 * 250);
            let mut ready = false;
            for poll in 0..max_polls {
                if poll > 0 && Instant::now() >= deadline {
                    break;
                }
                match probe.status(&step.profile) {
                    Ok(Some(current))
                        if current.running
                            && current.fresh
                            && current.id == state.id
                            && current.pid == state.pid => {}
                    _ => {
                        fail(
                            &mut report,
                            format!("{} lost supervisor ownership", step.profile.name),
                        );
                        break;
                    }
                }
                if probe.ready(step.port) {
                    match probe.owned(&self.project, state.pid, step.port) {
                        Ok(true) => {
                            ready = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            fail(
                                &mut report,
                                format!("{} port ownership unavailable: {e}", step.profile.name),
                            );
                            break;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                if poll + 1 < max_polls {
                    std::thread::sleep(
                        Duration::from_millis(250)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
            }
            if report.failed.is_some() {
                break;
            }
            if !ready {
                fail(
                    &mut report,
                    format!(
                        "{} not ready on loopback port {}",
                        step.profile.name, step.port
                    ),
                );
                break;
            }
        }
        report
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipv6_loopback_listener_counts_as_ready_when_supported() {
        if let Ok(listener) = std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) {
            assert!(System.ready(listener.local_addr().unwrap().port()));
        }
    }
    struct Fake {
        occupied: Option<u16>,
        lost: Option<String>,
        ready: HashSet<u16>,
        starts: Vec<String>,
    }
    impl Probe for Fake {
        fn available(&mut self, port: u16) -> io::Result<()> {
            if self.occupied == Some(port) {
                Err(io::ErrorKind::AddrInUse.into())
            } else {
                Ok(())
            }
        }
        fn status(&mut self, p: &Profile) -> io::Result<Option<RunState>> {
            Ok(self.starts.contains(&p.name).then(|| RunState {
                id: p.name.clone(),
                pid: 7,
                running: self.lost.as_deref() != Some(&p.name),
                fresh: true,
            }))
        }
        fn start(&mut self, p: &Profile) -> io::Result<RunState> {
            self.starts.push(p.name.clone());
            Ok(RunState {
                id: p.name.clone(),
                pid: 7,
                running: true,
                fresh: true,
            })
        }
        fn ready(&mut self, port: u16) -> bool {
            self.ready.contains(&port)
        }
        fn owned(&mut self, _: &Path, _: u32, port: u16) -> io::Result<bool> {
            Ok(self.ready.contains(&port))
        }
    }
    #[test]
    fn refuses_occupied_and_failed_prerequisites_without_starting_later_steps() {
        let root = std::env::temp_dir().join(format!(
            "kw-chain-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let store = Store::at(&root.join("settings"), &root).unwrap();
        for (name, port) in [("db", 15432), ("api", 18080)] {
            store.save(name, "echo reviewed", Some(port)).unwrap();
        }
        let plan = Review::plan_store(&root, &[("db".into(), 15432), ("api".into(), 18080)], store)
            .unwrap();
        let mut fake = Fake {
            occupied: Some(18080),
            lost: None,
            ready: [15432, 18080].into(),
            starts: Vec::new(),
        };
        let result = plan.run_with(&mut fake, 1);
        assert!(result.failed.is_some());
        assert!(fake.starts.is_empty());
        fake.occupied = None;
        fake.ready.clear();
        let result = plan.run_with(&mut fake, 1);
        assert_eq!(result.started.len(), 1);
        assert!(result.failed.is_some());
        assert_eq!(fake.starts, ["db"]);
        fake.starts.clear();
        fake.ready = [15432, 18080].into();
        let result = plan.run_with(&mut fake, 1);
        assert_eq!(result.started.len(), 2);
        assert!(result.failed.is_none());
        fake.starts.clear();
        fake.lost = Some("db".into());
        let result = plan.run_with(&mut fake, 1);
        assert_eq!(result.started.len(), 1);
        assert!(result.failed.as_deref().unwrap().contains("ownership"));
        assert_eq!(fake.starts, ["db"]);
        fake.lost = None;
        let result = plan.run_with(&mut fake, 1);
        assert!(result.started.is_empty());
        assert!(
            result
                .failed
                .as_deref()
                .unwrap()
                .contains("already supervised")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
