//! Resolve only the reviewed names, only for this launch. Never serialize the values.
use crate::{
    session,
    terminal::Terminal,
    vault::{SecretStore, Vault},
};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, Eq)]
pub struct Grant {
    root: PathBuf,
    settings: Vec<Option<String>>,
    command: String,
    names: Vec<String>,
}
pub(crate) fn valid_env(name: &str) -> bool {
    let reserved = [
        "DYLD_",
        "LD_",
        "BASH_",
        "RUST",
        "CARGO",
        "GIT_",
        "PYTHON",
        "NPM_",
        "NODE_",
        "SSH_",
        "GEM_",
        "RUBY",
        "PERL",
        "COMSPEC",
        "SYSTEMROOT",
        "PATHEXT",
    ];
    !matches!(
        name,
        "PATH"
            | "HOME"
            | "ENV"
            | "IFS"
            | "SHELL"
            | "PWD"
            | "CDPATH"
            | "TMPDIR"
            | "TEMP"
            | "TMP"
            | "SYSTEMDRIVE"
            | "WINDIR"
            | "USERPROFILE"
            | "HOMEDRIVE"
            | "HOMEPATH"
            | "APPDATA"
            | "LOCALAPPDATA"
            | "PROGRAMDATA"
            | "PROGRAMFILES"
            | "PROGRAMW6432"
            | "JAVA_HOME"
            | "VIRTUAL_ENV"
            | "NVM_DIR"
            | "PYENV_ROOT"
            | "LANG"
            | "LC_ALL"
            | "USER"
            | "ZDOTDIR"
            | "TERM"
            | "PS1"
            | "PS2"
            | "PS4"
            | "PROMPT_COMMAND"
    ) && !reserved.iter().any(|prefix| name.starts_with(prefix))
}
impl Grant {
    pub fn command(&self) -> &str {
        &self.command
    }
    pub fn names(&self) -> &[String] {
        &self.names
    }
    pub fn review<S: SecretStore>(
        vault: &Vault<S>,
        root: &Path,
        command: &str,
    ) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if vault.root() != root {
            return Err(io::Error::other("Vault belongs to a different project"));
        }
        crate::policy::check(&root, crate::policy::Action::Secret)?;
        crate::policy::check(&root, crate::policy::Action::Shell)?;
        if !session::profiles(&root).contains(&command) {
            return Err(io::Error::other("Choose a detected service profile"));
        }
        let names = vault
            .bindings()?
            .remove(command)
            .unwrap_or_default()
            .into_iter()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Err(io::Error::other("No secrets are bound to this profile"));
        }
        if !names.iter().all(|n| valid_env(n)) {
            return Err(io::Error::other(
                "Reserved runtime variables cannot be injected",
            ));
        }
        let files: &[&str] = match command.split_whitespace().next() {
            Some("cargo") => &[
                "Cargo.toml",
                "build.rs",
                ".cargo/config.toml",
                ".cargo/config",
                "rust-toolchain.toml",
                "rust-toolchain",
            ],
            Some("npm") => &[
                "package.json",
                ".npmrc",
                "package-lock.json",
                "npm-shrinkwrap.json",
            ],
            Some("python3") => &["manage.py", ".python-version", "pyproject.toml"],
            _ => return Err(io::Error::other("Unknown protected service")),
        };
        let settings = files
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let file = root.join(name);
                let meta = match file.symlink_metadata() {
                    Err(error) if index != 0 && error.kind() == io::ErrorKind::NotFound => {
                        return Ok(None);
                    }
                    other => other?,
                };
                if !meta.is_file() || meta.len() > 20 * 1024 * 1024 || file.canonicalize()? != file
                {
                    return Err(io::Error::other(
                        "Expected local service settings without links, up to 20 MiB",
                    ));
                }
                crate::updates::digest(&file).map(Some)
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            root,
            settings,
            command: command.into(),
            names,
        })
    }

    pub fn launch<S: SecretStore>(
        &self,
        vault: &Vault<S>,
        root: &Path,
        command: &str,
        cols: u16,
        rows: u16,
    ) -> io::Result<Terminal> {
        if &Self::review(vault, root, command)? != self {
            return Err(io::Error::other(
                "Secret binding or command changed. Review again.",
            ));
        }
        crate::policy::check(root, crate::policy::Action::Secret)?;
        crate::policy::check(root, crate::policy::Action::Shell)?;
        let vars = vault.profile_secrets(command)?;
        if vars.iter().map(|(name, _)| name).ne(self.names.iter())
            || &Self::review(vault, root, command)? != self
        {
            return Err(io::Error::other(
                "Service settings or secret bindings changed during launch",
            ));
        }
        if vars.iter().any(|(_, v)| v.bytes().contains(&0)) {
            return Err(io::Error::other("Environment values cannot contain NUL"));
        }
        Terminal::private_service(&self.root, cols, rows, &self.command, &vars)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fake;
    impl SecretStore for Fake {
        fn get(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
            Ok(Some(b"mock-only".to_vec()))
        }
        fn put(&self, _: &str, _: &[u8]) -> io::Result<()> {
            unreachable!()
        }
        fn delete(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn injected_values_reach_only_the_child_and_output_is_suppressed() {
        let root = std::env::temp_dir().join(format!("kw-private-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let vault = Vault::new(&root, root.join("refs.json"), Fake).unwrap();
        vault.register("KITWEFT_FAKE_TEST_VALUE").unwrap();
        vault.bind("cargo test", "KITWEFT_FAKE_TEST_VALUE").unwrap();
        let vars = vault.profile_secrets("cargo test").unwrap();
        #[cfg(unix)]
        let script = r#"printf '%s' "$KITWEFT_FAKE_TEST_VALUE"; printf '%s' "$KITWEFT_FAKE_TEST_VALUE" >&2; test ! -t 0 && ! (printf '%s' "$KITWEFT_FAKE_TEST_VALUE" >/dev/tty) && test -z "$KITWEFT_PARENT_SENTINEL" && test "$KITWEFT_FAKE_TEST_VALUE" = mock-only"#;
        #[cfg(windows)]
        let script = r#"echo %KITWEFT_FAKE_TEST_VALUE% & echo %KITWEFT_FAKE_TEST_VALUE% 1>&2 & if defined KITWEFT_PARENT_SENTINEL exit /b 6 & if not "%KITWEFT_FAKE_TEST_VALUE%"=="mock-only" exit /b 7"#;
        let mut t = Terminal::private_service(&root, 80, 24, script, &vars).unwrap();
        assert!(t.write(b"input").is_err());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            assert!(t.read_available().unwrap().is_empty());
            if let Some(status) = t.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(std::env::var_os("KITWEFT_FAKE_TEST_VALUE").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_settings_while_resolving_secret_invalidate_grant() {
        struct MutatingStore(PathBuf);
        impl SecretStore for MutatingStore {
            fn get(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                std::fs::write(self.0.join("build.rs"), "fn main() {}")?;
                Ok(Some(b"fixture".to_vec()))
            }
            fn put(&self, _: &str, _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
        }
        let root = std::env::temp_dir().join(format!("kw-mutating-vault-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let vault = Vault::new(&root, root.join("refs.json"), MutatingStore(root.clone())).unwrap();
        vault.register("DATABASE_URL").unwrap();
        vault.bind("cargo test", "DATABASE_URL").unwrap();
        let grant = Grant::review(&vault, &root, "cargo test").unwrap();
        assert!(!root.join("build.rs").exists());
        let error = grant
            .launch(&vault, &root, "cargo test", 80, 24)
            .err()
            .unwrap();
        assert!(error.to_string().contains("changed during launch"));
        assert!(root.join("build.rs").is_file());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn changed_binding_refuses_launch_before_running_any_process() {
        let root = std::env::temp_dir().join(format!("kw-grant-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let v = Vault::new(&root, root.join("refs.json"), Fake).unwrap();
        v.register("DATABASE_URL").unwrap();
        v.bind("cargo test", "DATABASE_URL").unwrap();
        let g = Grant::review(&v, &root, "cargo test").unwrap();
        assert_eq!(g.names, ["DATABASE_URL"]);
        let other = root.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("Cargo.toml"), "").unwrap();
        assert!(Grant::review(&v, &other, "cargo test").is_err());
        std::fs::write(root.join("Cargo.toml"), "# edited").unwrap();
        assert!(g.launch(&v, &root, "cargo test", 80, 24).is_err());
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert!(g.launch(&v, &root, "cargo run", 80, 24).is_err());
        v.unbind("cargo test", "DATABASE_URL").unwrap();
        assert!(g.launch(&v, &root, "cargo test", 80, 24).is_err());
        assert!(!valid_env("PATH") && !valid_env("LD_PRELOAD"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
