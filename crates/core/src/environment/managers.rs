//! Manager actions are previews. The existing service terminal owns launch and stop.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Manager {
    Rustup,
    Pyenv,
    Nvm,
    Mise,
    Brew,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    List,
    Install,
    Remove,
    Update,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Review {
    root: PathBuf,
    manager: Manager,
    action: Action,
    target: String,
    executable: PathBuf,
    identity: String,
    command: String,
}

impl Manager {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rustup => "rustup",
            Self::Pyenv => "pyenv",
            Self::Nvm => "nvm",
            Self::Mise => "mise",
            Self::Brew => "brew",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Rustup => "1.85.0 · stable / beta / nightly",
            Self::Nvm => "22.14.0",
            Self::Pyenv => "3.13.2",
            Self::Mise => "node@22.14.0 · python@3.13.2 · rust@1.85.0",
            Self::Brew => "node · node@22 · python@3.13 · rust",
        }
    }
}

fn args(manager: Manager, action: Action, target: &str) -> io::Result<String> {
    use Action::*;
    use Manager::*;
    if action == List {
        return Ok(match manager {
            Rustup => "toolchain list",
            Pyenv => "versions --bare",
            Nvm => {
                if cfg!(windows) {
                    "list"
                } else {
                    "ls"
                }
            }
            Mise => "ls --installed",
            Brew => "list --versions",
        }
        .into());
    }
    let invalid = || io::Error::other("Select a supported tool and an explicit version or formula");
    let numeric = |s: &str| {
        s.len() <= 32
            && s.split('.').count() == 3
            && s.split('.')
                .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
    };
    let channel = matches!(target, "stable" | "beta" | "nightly");
    let verb = match (manager, action) {
        (Rustup, Update) if channel => "update --no-self-update",
        (Rustup, Install) if channel || numeric(target) => "toolchain install",
        (Rustup, Remove) if channel || numeric(target) => "toolchain uninstall",
        (Nvm | Pyenv, Install | Remove) if numeric(target) => {
            if action == Install {
                "install"
            } else {
                "uninstall"
            }
        }
        (Mise, Install | Remove)
            if target.split_once('@').is_some_and(|(name, v)| {
                matches!(name, "python" | "node" | "rust") && numeric(v)
            }) =>
        {
            if action == Install {
                "install"
            } else {
                "uninstall"
            }
        }
        (Brew, Install | Update | Remove)
            if {
                let (name, version) = target
                    .split_once('@')
                    .map_or((target, None), |(k, v)| (k, Some(v)));
                matches!(name, "node" | "python" | "rust")
                    && version.is_none_or(|s| {
                        s.len() <= 20
                            && s.split('.').count() <= 3
                            && s.split('.')
                                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    })
            } =>
        {
            match action {
                Install => "install",
                Update => "upgrade",
                _ => "uninstall",
            }
        }
        _ => return Err(invalid()),
    };
    Ok(format!("{verb} {target}"))
}

fn program(root: &Path, manager: Manager) -> io::Result<PathBuf> {
    #[cfg(unix)]
    if manager == Manager::Nvm {
        let dir = std::env::var_os("NVM_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".nvm")))
            .filter(|d| d.is_absolute())
            .ok_or_else(|| io::Error::other("NVM directory unavailable"))?;
        let file = dir.join("nvm.sh").canonicalize()?;
        if !file.is_file() || file.starts_with(root) {
            return Err(io::Error::other(
                "Select a trusted nvm installation outside this project",
            ));
        }
        return Ok(file);
    }
    let name = format!("{}{}", manager.name(), std::env::consts::EXE_SUFFIX);
    crate::extensions::installed_program(root, &name)
}

fn script(manager: Manager, exe: &Path, arguments: &str) -> io::Result<String> {
    let path = exe
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other("Invalid manager path"))?;
    #[cfg(unix)]
    {
        let path = path.replace('\'', "'\\''");
        if manager == Manager::Nvm {
            return Ok(format!(
                r#"exec /bin/bash --noprofile --norc -c '. "$1" --no-use && shift && nvm "$@"' kitweft '{path}' {arguments}"#
            ));
        }
        Ok(format!("exec '{path}' {arguments}"))
    }
    #[cfg(not(unix))]
    {
        let _ = manager;
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        if path.contains(['%', '!', '"', '^', '&', '|', '<', '>']) {
            return Err(io::Error::other("Unsupported Windows manager path"));
        }
        Ok(format!(r#""{path}" {arguments}"#))
    }
}

pub fn review(root: &Path, manager: Manager, action: Action, target: &str) -> io::Result<Review> {
    let root = root.canonicalize()?;
    crate::policy::check(&root, crate::policy::Action::Shell)?;
    let target = if action == Action::List {
        ""
    } else {
        target.trim()
    };
    let arguments = args(manager, action, target)?;
    let executable = program(&root, manager)?;
    let metadata = fs::metadata(&executable)?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 * 1024 {
        return Err(io::Error::other(
            "Expected a regular manager file under 256 MiB",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o002 != 0 {
            return Err(io::Error::other("Manager file is writable by other users"));
        }
    }
    let identity = crate::updates::digest(&executable)?;
    let command = script(manager, &executable, &arguments)?;
    Ok(Review {
        root,
        manager,
        action,
        target: target.to_owned(),
        executable,
        identity,
        command,
    })
}
impl Review {
    pub fn working_directory(&self) -> &Path {
        // Never let project-local startup files configure a shared tool installation.
        self.executable
            .ancestors()
            .last()
            .expect("absolute manager executable")
    }
    pub fn command(&self) -> &str {
        &self.command
    }
    pub fn scope(&self) -> &'static str {
        match (self.manager, self.action) {
            (_, Action::List) => "Inspect installed versions. No installation requested.",
            (Manager::Brew, _) => {
                "Changes the shared Homebrew installation. Dependencies and other projects may be affected."
            }
            (_, Action::Remove) => {
                "Removes a shared runtime. Other projects using it may stop working."
            }
            _ => {
                "Changes the user tool installation. May download software, run installers and affect other projects."
            }
        }
    }
    pub fn matches(&self, manager: Manager, target: &str) -> bool {
        manager == self.manager && (self.action == Action::List || target.trim() == self.target)
    }
    pub fn confirm_launch(&self, root: &Path, command: &str) -> io::Result<()> {
        if command != self.command
            || review(root, self.manager, self.action, &self.target)? != *self
        {
            return Err(io::Error::other(
                "Tool manager or command changed. Review again.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn manager_identity_and_scope_are_rechecked_before_launch() {
        use std::os::unix::fs::PermissionsExt;
        const MODE: &str = "KITWEFT_TEST_TOOL_BIN";
        if let Some(path) = std::env::var_os(MODE) {
            let root = std::env::current_dir().unwrap();
            assert!(
                root.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("kw-manager-")
            );
            let exe = PathBuf::from(path).join("mise");
            assert_eq!(exe.parent().unwrap().parent(), root.parent());
            let plan = review(&root, Manager::Mise, Action::Install, "rust@1.85.0").unwrap();
            assert_ne!(plan.working_directory(), root);
            plan.confirm_launch(&root, plan.command()).unwrap();
            assert!(
                plan.confirm_launch(&root, "mise install node@22.1.0")
                    .is_err()
            );
            let before = exe.metadata().unwrap().modified().unwrap();
            fs::write(&exe, "#!/bin/sh\nexit 2\n").unwrap();
            fs::File::options()
                .write(true)
                .open(&exe)
                .unwrap()
                .set_modified(before)
                .unwrap();
            assert!(plan.confirm_launch(&root, plan.command()).is_err());
            return;
        }
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = parent.join(format!("kw-manager-{}", std::process::id()));
        let bin = parent.join(format!("kw-manager-bin-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(&bin).unwrap();
        let exe = bin.join("mise");
        fs::write(&exe, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","environment::managers::tests::manager_identity_and_scope_are_rechecked_before_launch"])
            .current_dir(&root).env("PATH",&bin).env(MODE,&bin).status().unwrap();
        assert!(status.success());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "#!/bin/sh\nexit 2\n");
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(bin).unwrap();
    }
    #[test]
    fn actions_never_accept_shell_syntax_or_unscoped_updates() {
        use Action::*;
        use Manager::*;
        for tool in [Rustup, Mise, Nvm, Pyenv, Brew] {
            for value in [
                "",
                "1.2.3;echo bad",
                "1.2.3\nBAD",
                "--force",
                "../rust",
                "node@",
                "node@20/../../",
            ] {
                for action in [Install, Update, Remove] {
                    assert!(args(tool, action, value).is_err());
                }
            }
        }
        assert_eq!(
            args(Rustup, Update, "stable").unwrap(),
            "update --no-self-update stable"
        );
        assert_eq!(args(Brew, Update, "node@22").unwrap(), "upgrade node@22");
        assert_eq!(
            args(Mise, Install, "python@3.13.1").unwrap(),
            "install python@3.13.1"
        );
        assert_eq!(args(Pyenv, Remove, "3.13.1").unwrap(), "uninstall 3.13.1");
        assert_eq!(args(Nvm, Install, "22.1.0").unwrap(), "install 22.1.0");
    }
}
