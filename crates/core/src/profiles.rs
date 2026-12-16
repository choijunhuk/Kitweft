//! User-owned service command profiles scoped to a canonical project folder.
pub mod login;
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MAX_PROFILE: u64 = 8 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub name: String,
    pub command: String,
    pub project: PathBuf,
    pub required_free_tcp_port: Option<u16>,
}
impl Profile {
    pub fn check_preconditions(&self) -> io::Result<()> {
        if let Some(port) = self.required_free_tcp_port {
            crate::monitor::reserve(port).map_err(|error| {
                io::Error::other(format!("TCP port {port} is unavailable: {error}"))
            })?;
        }
        Ok(())
    }
}

pub struct Store {
    project: PathBuf,
    settings: PathBuf,
}
pub struct Listing {
    pub profiles: Vec<Profile>,
    pub invalid: Vec<String>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn project_id(project: &Path) -> io::Result<String> {
    let path = project
        .to_str()
        .ok_or_else(|| io::Error::other("Project path must be UTF-8"))?;
    let hash = path.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x100000001b3)
    });
    Ok(format!("{hash:016x}"))
}
fn checked_dir(path: &Path, create: bool) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Settings directory is not a regular directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(path)
            }
            #[cfg(not(unix))]
            {
                fs::create_dir(path)
            }
        }
        Err(error) => Err(error),
    }
}
impl Store {
    pub fn open(project: &Path) -> io::Result<Self> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| io::Error::other("User settings directory unavailable"))?;
        Self::at(&PathBuf::from(home).join(".kitweft"), project)
    }
    pub fn at(settings: &Path, project: &Path) -> io::Result<Self> {
        let project = project.canonicalize()?;
        if !project.is_dir() {
            return Err(io::Error::other("Project folder unavailable"));
        }
        Ok(Self {
            settings: settings.to_path_buf(),
            project,
        })
    }
    fn dir(&self, create: bool) -> io::Result<PathBuf> {
        let profiles = self.settings.join("service-profiles");
        let scoped = profiles.join(project_id(&self.project)?);
        for path in [&self.settings, &profiles, &scoped] {
            checked_dir(path, create)?;
        }
        Ok(scoped)
    }
    pub fn save(
        &self,
        name: &str,
        command: &str,
        required_free_tcp_port: Option<u16>,
    ) -> io::Result<()> {
        if !valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use 1 to 64 letters, digits, _ or -",
            ));
        }
        if command.trim().is_empty()
            || command.len() > 2048
            || command.chars().any(char::is_control)
            || crate::memory::sensitive(command)
            || credential_url(command)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a single command without embedded secrets",
            ));
        }
        if required_free_tcp_port == Some(0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a nonzero TCP port",
            ));
        }
        let dir = self.dir(true)?;
        let path = dir.join(format!("{name}.json"));
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| io::Error::other(error.to_string()))?
            .as_nanos();
        let temp = dir.join(format!(".{name}-{}-{stamp}.tmp", std::process::id()));
        let data = serde_json::to_vec(
            &json!({"name":name,"project":self.project,"command":command,"required_free_tcp_port":required_free_tcp_port}),
        )?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        let write = (|| -> io::Result<()> {
            use io::Write;
            file.write_all(&data)?;
            file.sync_all()?;
            fs::hard_link(&temp, &path)
        })();
        let _ = fs::remove_file(&temp);
        write
    }
    pub fn list(&self) -> io::Result<Listing> {
        let dir = match self.dir(false) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Listing {
                    profiles: Vec::new(),
                    invalid: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let mut names = Vec::new();
        let mut invalid = Vec::new();
        for entry in fs::read_dir(dir)? {
            let name = match entry?.file_name().into_string() {
                Ok(name) => name,
                Err(_) => {
                    invalid.push("non-UTF-8 filename".into());
                    continue;
                }
            };
            if let Some(name) = name.strip_suffix(".json") {
                if valid_name(name) {
                    names.push(name.to_owned());
                } else {
                    invalid.push("invalid filename".into());
                }
            }
        }
        names.sort();
        let mut profiles = Vec::new();
        for name in names {
            match self.get(&name) {
                Ok(profile) => profiles.push(profile),
                Err(_) => invalid.push(name),
            }
        }
        Ok(Listing { profiles, invalid })
    }
    pub fn get(&self, name: &str) -> io::Result<Profile> {
        if !valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid profile name",
            ));
        }
        let path = self.dir(false)?.join(format!("{name}.json"));
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() > MAX_PROFILE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Profile is not a small regular file",
            ));
        }
        let data: Value = serde_json::from_slice(&fs::read(path)?)?;
        let actual_name = data["name"]
            .as_str()
            .ok_or_else(|| io::Error::other("Profile name missing"))?;
        let project = data["project"]
            .as_str()
            .ok_or_else(|| io::Error::other("Project association missing"))?;
        let command = data["command"]
            .as_str()
            .ok_or_else(|| io::Error::other("Command missing"))?;
        if actual_name != name
            || project != self.project.to_string_lossy()
            || command.trim().is_empty()
            || command.len() > 2048
            || command.chars().any(char::is_control)
            || crate::memory::sensitive(command)
            || credential_url(command)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Profile validation failed",
            ));
        }
        let port = match &data["required_free_tcp_port"] {
            Value::Null => None,
            value => Some(
                value
                    .as_u64()
                    .filter(|n| (1..=65535).contains(n))
                    .ok_or_else(|| io::Error::other("Invalid TCP port"))? as u16,
            ),
        };
        Ok(Profile {
            name: name.to_owned(),
            command: command.to_owned(),
            project: self.project.clone(),
            required_free_tcp_port: port,
        })
    }
}
fn credential_url(command: &str) -> bool {
    command.split("://").skip(1).any(|after| {
        let authority = after
            .split(|ch: char| ch == '/' || ch == '?' || ch == '#' || ch.is_whitespace())
            .next()
            .unwrap_or("");
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_load_scope_and_secret_refusal() {
        let tmp = std::env::temp_dir().join(format!("kitweft-profiles-{}", std::process::id()));
        let settings = tmp.join("settings");
        let project = tmp.join("project");
        let other = tmp.join("other");
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&other).unwrap();
        let store = Store::at(&settings, &project).unwrap();
        store.save("web", "cargo run", Some(3000)).unwrap();
        assert_eq!(store.get("web").unwrap().required_free_tcp_port, Some(3000));
        assert_eq!(store.list().unwrap().profiles.len(), 1);
        assert!(store.save("web", "echo replacement", None).is_err());
        assert!(store.save("bad/name", "echo x", None).is_err());
        assert!(
            store
                .save("secret", "export SERVICE_TOKEN=value", None)
                .is_err()
        );
        assert!(store.save("url", "postgres://app:secret@db", None).is_err());
        assert!(store.save("port", "true", Some(0)).is_err());
        assert!(
            Store::at(&settings, &other)
                .unwrap()
                .list()
                .unwrap()
                .profiles
                .is_empty()
        );
        fs::remove_dir_all(tmp).unwrap();
    }
    #[test]
    fn damaged_profile_and_orphan_temp_do_not_hide_valid_items() {
        let tmp =
            std::env::temp_dir().join(format!("kitweft-profiles-damage-{}", std::process::id()));
        let settings = tmp.join("settings");
        let project = tmp.join("project");
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&project).unwrap();
        let store = Store::at(&settings, &project).unwrap();
        store.save("good", "cargo test", None).unwrap();
        let dir = store.dir(false).unwrap();
        fs::write(dir.join("bad.json"), b"{}").unwrap();
        fs::write(dir.join(".orphan.tmp"), b"partial").unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.profiles.len(), 1);
        assert_eq!(list.invalid, ["bad"]);
        store.save("next", "cargo build", None).unwrap();
        assert_eq!(store.list().unwrap().profiles.len(), 2);
        fs::remove_dir_all(tmp).unwrap();
    }
}
