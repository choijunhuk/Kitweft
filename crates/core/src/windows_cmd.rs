//! Pure command formatting can also be verified on non-Windows hosts.
use std::io;

/// Explicit UTF-16 environment for a protected service or the system SSH client.
pub(crate) struct PrivateEnvironment(Vec<u16>);
impl PrivateEnvironment {
    pub(crate) fn build<'a>(
        bindings: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> io::Result<Self> {
        Self::from_bindings(bindings, false)
    }
    pub(crate) fn ssh() -> io::Result<Self> {
        Self::from_bindings([], true)
    }
    fn from_bindings<'a>(
        bindings: impl IntoIterator<Item = (&'a str, &'a [u8])>,
        ssh: bool,
    ) -> io::Result<Self> {
        use std::collections::BTreeMap;
        let mut rows = BTreeMap::new();
        let system: Vec<_> = [
            "SYSTEMROOT",
            "SYSTEMDRIVE",
            "WINDIR",
            "COMSPEC",
            "PATH",
            "PATHEXT",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "PROGRAMW6432",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "JAVA_HOME",
            "SSH_AUTH_SOCK",
        ]
        .into_iter()
        .filter(|key| {
            if ssh {
                !matches!(*key, "JAVA_HOME" | "CARGO_HOME" | "RUSTUP_HOME")
            } else {
                *key != "SSH_AUTH_SOCK"
            }
        })
        .filter_map(|key| std::env::var_os(key).map(|v| (key, v)))
        .collect();
        for (key, value) in &system {
            rows.insert(
                *key,
                value
                    .to_str()
                    .ok_or_else(|| io::Error::other("Invalid Windows system environment"))?,
            );
        }
        let initial = rows.len();
        for (name, bytes) in bindings {
            if !crate::vault::valid_name(name)
                || !crate::secure_service::valid_env(name)
                || bytes.contains(&0)
            {
                return Err(io::Error::other("Invalid protected environment binding"));
            }
            let value = std::str::from_utf8(bytes)
                .map_err(|_| io::Error::other("Windows service secrets must be UTF-8"))?;
            if rows.insert(name, value).is_some() {
                return Err(io::Error::other(
                    "Duplicate or reserved environment binding",
                ));
            }
        }
        if ssh {
            rows.insert("SSH_ASKPASS_REQUIRE", "never");
        } else if rows.len() == initial {
            return Err(io::Error::other("No protected bindings"));
        }
        let size = 1 + rows
            .iter()
            .map(|(name, value)| name.len() + 2 + value.encode_utf16().count())
            .sum::<usize>();
        if size > 32767 {
            return Err(io::Error::other(
                "Protected environment exceeds 32767 UTF-16 units",
            ));
        }
        let mut block = Vec::with_capacity(size);
        for (name, value) in rows {
            block.extend(name.encode_utf16());
            block.push(b'=' as u16);
            block.extend(value.encode_utf16());
            block.push(0);
        }
        block.push(0);
        Ok(Self(block))
    }
    pub(crate) fn units(&self) -> &[u16] {
        &self.0
    }
}
impl Drop for PrivateEnvironment {
    fn drop(&mut self) {
        for unit in &mut self.0 {
            // SAFETY: each unit is an exclusively borrowed initialized allocation.
            unsafe { std::ptr::write_volatile(unit, 0) };
        }
    }
}

pub fn cwd(path: &str) -> io::Result<&str> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let b = path.as_bytes();
    if b.len() < 3
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || b[2] != b'\\'
        || path.contains('\0')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cmd.exe requires a local drive path",
        ));
    }
    Ok(path)
}

pub fn command_line(script: Option<&str>) -> String {
    match script {
        Some(command) => format!("cmd.exe /D /Q /S /C \"{command}\""),
        None => "cmd.exe /D /Q /K".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::PrivateEnvironment;

    #[test]
    fn isolated_block_has_sorted_names_unicode_and_double_terminator() {
        let block =
            PrivateEnvironment::build([("Z_TEST", "값🦀=x".as_bytes()), ("A_TEST", b"test")])
                .unwrap();
        let units = block.units();
        assert!(units.ends_with(&[0, 0]));
        let rows = String::from_utf16(&units[..units.len() - 2]).unwrap();
        let mut names = Vec::new();
        for row in rows.split('\0') {
            let (key, value) = row.split_once('=').unwrap();
            if key == "Z_TEST" {
                assert_eq!(value, "값🦀=x");
            }
            names.push(key);
        }
        assert!(names.windows(2).all(|p| p[0] < p[1]));
        assert!(names.contains(&"Z_TEST") && names.contains(&"A_TEST"));
    }

    #[test]
    fn ssh_block_does_not_enable_password_prompts() {
        let env = PrivateEnvironment::ssh().unwrap();
        let text = String::from_utf16(env.units()).unwrap();
        assert!(text.split('\0').any(|s| s == "SSH_ASKPASS_REQUIRE=never"));
        assert!(!text.split('\0').any(|s| s.starts_with("SSH_ASKPASS=")
            || s.starts_with("CARGO_HOME=")
            || s.starts_with("KITWEFT_PARENT_SENTINEL=")));
    }
    #[test]
    fn invalid_bindings_never_form_an_environment() {
        for name in [
            "PATH",
            "path",
            "SystemRoot",
            "A=B",
            "EMPTY KEY",
            "LD_PRELOAD",
            "NPM_CONFIG_PREFIX",
            "",
        ] {
            assert!(PrivateEnvironment::build([(name, b"value".as_slice())]).is_err());
        }
        for bytes in [b"first\0second".as_slice(), &[0xff], &vec![1; 32768]] {
            assert!(PrivateEnvironment::build([("TEST", bytes)]).is_err());
        }
        assert!(PrivateEnvironment::build([("TEST", b"1".as_slice()), ("TEST", b"2")]).is_err());
        assert!(PrivateEnvironment::build([]).is_err());
    }
    #[test]
    fn verbatim_drive_and_quoted_command() {
        assert_eq!(
            super::cwd(r"\\?\C:\demo folder").unwrap(),
            r"C:\demo folder"
        );
        assert!(super::cwd(r"\\?\UNC\server\share").is_err());
        assert!(super::cwd(r"\\server\share").is_err());
        assert_eq!(
            super::command_line(Some(r#""C:\Program Files\node.exe" "my app.js""#)),
            r#"cmd.exe /D /Q /S /C ""C:\Program Files\node.exe" "my app.js"""#
        );
        assert_eq!(super::command_line(None), "cmd.exe /D /Q /K");
    }
}
