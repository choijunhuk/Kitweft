//! Explicit, removable per-user login entries for already saved profiles.
use super::*;
use crate::{policy, updates};
use std::env;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Review {
    profile: Option<Profile>,
    helper: PathBuf,
    entry: Entry,
    content: String,
    token: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Entry {
    #[cfg(any(unix, test))]
    File(PathBuf),
    #[cfg(windows)]
    Windows(String),
}

fn invalid() -> io::Error {
    io::Error::other("Login entry or profile changed. Review again.")
}
fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(invalid)
}
fn helper() -> io::Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(format!("kitweft-supervise{}", env::consts::EXE_SUFFIX)))
}
fn entry(home: &Path, label: &str) -> io::Result<Entry> {
    #[cfg(target_os = "macos")]
    return Ok(Entry::File(
        home.join("Library/LaunchAgents")
            .join(format!("{label}.plist")),
    ));
    #[cfg(target_os = "linux")]
    {
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        return Ok(Entry::File(
            config.join("autostart").join(format!("{label}.desktop")),
        ));
    }
    #[cfg(windows)]
    {
        let _ = home;
        Ok(Entry::Windows(label.into()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (home, label);
        Err(io::Error::other("Login service unavailable on this OS"))
    }
}
#[derive(PartialEq, Eq, Debug)]
struct Ticket<'a> {
    project: &'a str,
    name: &'a str,
    digest: &'a str,
    restarts: u8,
    idle: u16,
}
fn parse(token: &str) -> io::Result<Ticket<'_>> {
    let mut fields = token.split('.');
    let project = fields.next().ok_or_else(invalid)?;
    let name = fields.next().ok_or_else(invalid)?;
    let digest = fields.next().ok_or_else(invalid)?;
    let restarts = fields
        .next()
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    let idle = fields
        .next()
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    if fields.next().is_some()
        || project.len() != 16
        || digest.len() != 64
        || !project
            .bytes()
            .chain(digest.bytes())
            .all(|b| b.is_ascii_hexdigit())
        || !valid_name(name)
        || restarts > 3
        || idle > 3600
    {
        return Err(invalid());
    }
    Ok(Ticket {
        project,
        name,
        digest,
        restarts,
        idle,
    })
}
fn label(project: &str, name: &str) -> String {
    format!("dev.kitweft.service.{project}.{name}")
}
#[cfg(any(target_os = "macos", test))]
fn plist(path: &str, label: &str, token: &str) -> String {
    let escaped = path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array><string>{escaped}</string><string>--login-profile</string><string>{token}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    )
}
#[cfg(any(target_os = "linux", test))]
fn desktop(path: &str, name: &str, token: &str) -> io::Result<String> {
    if path.contains(['"', '\\', '$', '`', '%']) {
        return Err(io::Error::other(
            "Move Kitweft to a simple installation path",
        ));
    }
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Kitweft · {name}\nExec=\"{path}\" --login-profile {token}\nTerminal=false\n"
    ))
}
#[cfg(any(windows, test))]
fn windows_command(path: &str, token: &str) -> io::Result<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let value = format!(r#""{path}" --login-profile {token}"#);
    if path.contains('"') || value.encode_utf16().count() >= 260 {
        return Err(io::Error::other("Choose a shorter installation path"));
    }
    Ok(value)
}
fn render(helper: &Path, token: &str) -> io::Result<String> {
    let t = parse(token)?;
    let path = helper
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(invalid)?;
    #[cfg(target_os = "macos")]
    return Ok(plist(path, &label(t.project, t.name), token));
    #[cfg(target_os = "linux")]
    return desktop(path, t.name, token);
    #[cfg(windows)]
    {
        let _ = t;
        windows_command(path, token)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (t, path);
        Err(invalid())
    }
}

impl Entry {
    fn read(&self) -> io::Result<Option<String>> {
        match self {
            #[cfg(any(unix, test))]
            Self::File(path) => {
                if path.parent().is_none_or(Path::is_symlink) {
                    return Err(invalid());
                }
                match path.symlink_metadata() {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Ok(meta) if meta.is_file() && meta.len() <= 16384 => {}
                    _ => return Err(invalid()),
                }
                Ok(Some(fs::read_to_string(path)?))
            }
            #[cfg(windows)]
            Self::Windows(key) => registry::read(key),
        }
    }
    fn change(&self, content: &str, remove: bool) -> io::Result<()> {
        let previous = self.read()?;
        if previous.as_deref() != remove.then_some(content) {
            return Err(invalid());
        }
        match self {
            #[cfg(any(unix, test))]
            Self::File(path) => {
                if remove {
                    return fs::remove_file(path);
                }
                let dir = path.parent().ok_or_else(invalid)?;
                fs::create_dir_all(dir)?;
                checked_dir(dir, false)?;
                let temp = dir.join(format!(
                    ".kw-login-{}-{}.tmp",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(io::Error::other)?
                        .as_nanos()
                ));
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&temp)?;
                let result = (|| {
                    use std::io::Write;
                    file.write_all(content.as_bytes())?;
                    file.sync_all()?;
                    drop(file);
                    fs::hard_link(&temp, path)
                })();
                let _ = fs::remove_file(temp);
                result
            }
            #[cfg(windows)]
            Self::Windows(key) => registry::change(key, content, remove),
        }
    }
}

#[cfg(windows)]
mod registry {
    use super::*;
    use windows_sys::Win32::System::Registry::*;
    const RUN: windows_sys::core::PCWSTR =
        windows_sys::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }
    pub(super) fn read(name: &str) -> io::Result<Option<String>> {
        let mut value = [0u16; 512];
        let mut size = std::mem::size_of_val(&value) as u32;
        // SAFETY: UTF-16 strings are terminated. size describes the writable buffer in bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == 2 {
            return Ok(None);
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let text = value
            .get(..size as usize / 2)
            .and_then(|v| v.strip_suffix(&[0]))
            .ok_or_else(invalid)?;
        Ok(Some(String::from_utf16(text).map_err(|_| invalid())?))
    }
    pub(super) fn change(name: &str, content: &str, remove: bool) -> io::Result<()> {
        let name = wide(name);
        let value = wide(content);
        // SAFETY: both buffers live for this call. Only the reviewed current-user value is modified.
        let status = unsafe {
            if remove {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, name.as_ptr())
            } else {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    name.as_ptr(),
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            }
        };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }
}

fn policy_check(profile: &Profile) -> io::Result<()> {
    policy::check(&profile.project, policy::Action::Shell)?;
    policy::check(&profile.project, policy::Action::Workflow)
}
fn reviewed_token(profile: &Profile, store: &Store, restarts: u8, idle: u16) -> io::Result<String> {
    if !valid_name(&profile.name) || restarts > 3 || idle > 3600 {
        return Err(invalid());
    }
    let path = store.dir(false)?.join(format!("{}.json", profile.name));
    if store.get(&profile.name)? != *profile {
        return Err(invalid());
    }
    let digest = updates::digest(&path)?;
    if store.get(&profile.name)? != *profile || updates::digest(&path)? != digest {
        return Err(invalid());
    }
    Ok(format!(
        "{}.{}.{digest}.{restarts}.{idle}",
        project_id(&profile.project)?,
        profile.name
    ))
}

impl Review {
    pub fn removing(&self) -> bool {
        self.profile.is_none()
    }
    pub fn description(&self) -> String {
        let action = if self.removing() {
            "Remove login entry"
        } else {
            "Start this saved command at each user login"
        };
        let destination = match &self.entry {
            #[cfg(any(unix, test))]
            Entry::File(path) => path.display().to_string(),
            #[cfg(windows)]
            Entry::Windows(name) => format!("Current user · Run · {name}"),
        };
        format!(
            "{action} · {destination}\nSupervisor · {}",
            self.helper.display()
        )
    }
    pub fn prepare(profile: &Profile, restarts: u8, idle: u16) -> io::Result<Self> {
        let home = home()?;
        let id = project_id(&profile.project)?;
        let target = entry(&home, &label(&id, &profile.name))?;
        Self::at(
            profile,
            &Store::open(&profile.project)?,
            restarts,
            idle,
            helper()?,
            target,
        )
    }
    fn at(
        profile: &Profile,
        store: &Store,
        restarts: u8,
        idle: u16,
        helper: PathBuf,
        entry: Entry,
    ) -> io::Result<Self> {
        if !valid_name(&profile.name) {
            return Err(invalid());
        }
        if let Some(current) = entry.read()? {
            return Self::existing(&profile.project, &profile.name, entry, current);
        }
        if !helper.is_absolute()
            || !helper.symlink_metadata()?.is_file()
            || helper
                .canonicalize()?
                .starts_with(profile.project.canonicalize()?)
        {
            return Err(io::Error::other(
                "Install the supervisor outside this workspace first",
            ));
        }
        policy_check(profile)?;
        let token = reviewed_token(profile, store, restarts, idle)?;
        let content = render(&helper, &token)?;
        Ok(Self {
            profile: Some(profile.clone()),
            helper,
            entry,
            content,
            token,
        })
    }
    fn existing(project: &Path, name: &str, entry: Entry, content: String) -> io::Result<Self> {
        let token = content
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.'))
            .find(|v| parse(v).is_ok())
            .ok_or_else(invalid)?
            .to_owned();
        let t = parse(&token)?;
        if t.name != name || t.project != project_id(project)? {
            return Err(invalid());
        }
        // An app update can move the companion. Accept only the exact generated format.
        #[cfg(target_os = "macos")]
        let path = content
            .split_once("<array><string>")
            .and_then(|(_, s)| s.split_once("</string>"))
            .map(|(s, _)| {
                s.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
            })
            .ok_or_else(invalid)?;
        #[cfg(target_os = "linux")]
        let path = content
            .split_once("Exec=\"")
            .and_then(|(_, s)| s.split_once('"'))
            .map(|(s, _)| s.to_owned())
            .ok_or_else(invalid)?;
        #[cfg(windows)]
        let path = content
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .map(|(s, _)| s.to_owned())
            .ok_or_else(invalid)?;
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let path = String::new();
        let helper = PathBuf::from(path);
        let binary = format!("kitweft-supervise{}", env::consts::EXE_SUFFIX);
        if !helper.is_absolute()
            || helper.file_name() != Some(std::ffi::OsStr::new(&binary))
            || render(&helper, &token)? != content
        {
            return Err(invalid());
        }
        Ok(Self {
            profile: None,
            entry,
            helper,
            content,
            token,
        })
    }
    pub fn removal(project: &Path, name: &str) -> io::Result<Self> {
        if !valid_name(name) {
            return Err(io::Error::other("Enter the saved profile name first"));
        }
        let project = project.canonicalize()?;
        let target = entry(&home()?, &label(&project_id(&project)?, name))?;
        let content = target
            .read()?
            .ok_or_else(|| io::Error::other("No login entry for this name"))?;
        Self::existing(&project, name, target, content)
    }
    pub fn remove(&self, project: &Path, name: &str) -> io::Result<()> {
        let _guard = lock()?;
        if !self.removing() || Self::removal(project, name)? != *self {
            return Err(invalid());
        }
        self.change()
    }
    pub fn apply(&self, profile: &Profile, restarts: u8, idle: u16) -> io::Result<()> {
        if self.removing() {
            return self.remove(&profile.project, &profile.name);
        }
        let _guard = lock()?;
        if Self::prepare(profile, restarts, idle)? != *self {
            return Err(invalid());
        }
        self.change()
    }
    fn change(&self) -> io::Result<()> {
        self.entry.change(&self.content, self.removing())?;
        if self.entry.read()?.as_deref() != (!self.removing()).then_some(self.content.as_str()) {
            return Err(invalid());
        }
        Ok(())
    }
}

fn lock() -> io::Result<fs::File> {
    let dir = home()?.join(".kitweft");
    checked_dir(&dir, true)?;
    let path = dir.join("login-settings.lock");
    if path.is_symlink() {
        return Err(invalid());
    }
    crate::settings_lock(
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?,
    )
}

pub struct Approved {
    pub profile: Profile,
    pub restarts: u8,
    pub idle: u16,
}
pub fn approved(token: &str) -> io::Result<Approved> {
    let ticket = parse(token)?;
    let home = home()?;
    let target = entry(&home, &label(ticket.project, ticket.name))?;
    approved_at(token, &home.join(".kitweft"), &helper()?, &target)
}
fn approved_at(token: &str, settings: &Path, helper: &Path, entry: &Entry) -> io::Result<Approved> {
    let ticket = parse(token)?;
    if entry.read()?.as_deref() != Some(&render(helper, token)?) {
        return Err(invalid());
    }
    let dir = settings.join("service-profiles");
    let scoped = dir.join(ticket.project);
    for folder in [settings, &dir, &scoped] {
        checked_dir(folder, false)?;
    }
    let file = scoped.join(format!("{}.json", ticket.name));
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_PROFILE || updates::digest(&file)? != ticket.digest {
        return Err(invalid());
    }
    let data: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let project = Path::new(data["project"].as_str().ok_or_else(invalid)?);
    let store = Store::at(settings, project)?;
    let profile = store.get(ticket.name)?;
    if reviewed_token(&profile, &store, ticket.restarts, ticket.idle)? != token {
        return Err(invalid());
    }
    policy_check(&profile)?;
    profile.check_preconditions()?;
    Ok(Approved {
        profile,
        restarts: ticket.restarts,
        idle: ticket.idle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_entry_arguments_cannot_embed_command_text() {
        let token = format!("abcdef0123456789.api.{}.2.300", "a".repeat(64));
        assert_eq!(parse(&token).unwrap().idle, 300);
        for bad in [
            token.replace("api", "../api"),
            token.replace(".2.", ".4."),
            token.replace(".300", ".3601"),
            format!("{token}.more"),
        ] {
            assert!(parse(&bad).is_err());
        }
        assert!(
            plist("/Some & Other/<helper>", "example", &token)
                .contains("/Some &amp; Other/&lt;helper&gt;")
        );
        assert!(
            desktop("/opt/Kit weft/service", "api", &token)
                .unwrap()
                .contains("Exec=\"/opt/Kit weft/service\" --login-profile")
        );
        assert!(desktop("/opt/%f", "api", &token).is_err());
        assert!(
            windows_command(r"C:\Kit weft\service.exe", &token)
                .unwrap()
                .starts_with(r#""C:\Kit weft\service.exe" --login-profile "#)
        );
        assert!(windows_command(&"x".repeat(250), &token).is_err());
    }
    #[test]
    fn isolated_entry_requires_exact_profile_and_rejects_changed_or_removed_approval() {
        let base = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kitweft-login-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let project = base.join("project");
        fs::create_dir(&project).unwrap();
        let settings = base.join("settings");
        let store = Store::at(&settings, &project).unwrap();
        store
            .save("example", "echo LOCAL_LOGIN_SAMPLE", None)
            .unwrap();
        let profile = store.get("example").unwrap();
        let folder = base.join("Supervisor & Test");
        fs::create_dir(&folder).unwrap();
        let helper = folder.join(format!("kitweft-supervise{}", env::consts::EXE_SUFFIX));
        fs::write(&helper, "fixture").unwrap();
        let path = base.join("isolated-entry");
        let entry = Entry::File(path.clone());
        let plan = Review::at(&profile, &store, 2, 300, helper.clone(), entry.clone()).unwrap();
        assert!(!plan.content.contains("LOCAL_LOGIN_SAMPLE"));
        assert!(!path.exists() && !plan.removing());
        assert!(approved_at(&plan.token, &settings, &helper, &entry).is_err());
        entry.change(&plan.content, false).unwrap();
        assert!(entry.change(&plan.content, false).is_err());
        #[cfg(target_os = "macos")]
        assert!(
            std::process::Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(&path)
                .output()
                .unwrap()
                .status
                .success()
        );
        let grant = approved_at(&plan.token, &settings, &helper, &entry).unwrap();
        assert_eq!(grant.profile, profile);
        assert_eq!((grant.restarts, grant.idle), (2, 300));
        let file = store.dir(false).unwrap().join("example.json");
        let bytes = fs::read(&file).unwrap();
        fs::write(
            &file,
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace("LOCAL_LOGIN_SAMPLE", "REPLACEMENT"),
        )
        .unwrap();
        assert!(approved_at(&plan.token, &settings, &helper, &entry).is_err());
        let removal = Review::at(
            &store.get("example").unwrap(),
            &store,
            0,
            0,
            helper.clone(),
            entry.clone(),
        )
        .unwrap();
        assert!(removal.removing());
        let moved = base
            .join("new install")
            .join(format!("kitweft-supervise{}", env::consts::EXE_SUFFIX));
        assert_eq!(
            Review::at(&profile, &store, 0, 0, moved, entry.clone()).unwrap(),
            removal
        );
        assert!(Review::existing(&project, "other", entry.clone(), plan.content.clone()).is_err());
        fs::write(&path, "unrelated setting").unwrap();
        assert!(entry.change(&removal.content, true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "unrelated setting");
        fs::write(&path, &plan.content).unwrap();
        entry.change(&removal.content, true).unwrap();
        assert!(!path.exists());
        fs::write(&file, bytes).unwrap();
        assert!(approved_at(&plan.token, &settings, &helper, &entry).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
