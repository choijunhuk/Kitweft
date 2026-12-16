//! Explicit local file, selection and diagnostic exchange with an external IDE.
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Kitweft,
    External,
}
impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Kitweft => "kitweft",
            Self::External => "external",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub line: u32,
    pub column: u32,
    pub severity: String,
    pub message: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub relative: PathBuf,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub diagnostics: Vec<Diagnostic>,
}
pub struct Bridge {
    root: PathBuf,
    folder: PathBuf,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
/// A UTF-16 position must not fall inside a surrogate pair or the CRLF separator.
pub fn offset(text: &str, line: u32, column: u32) -> Option<usize> {
    let mut lines = text.split('\n');
    let mut start = 0;
    for _ in 0..line.checked_sub(1)? {
        start += lines.next()?.len() + 1;
    }
    let row = lines.next()?;
    let row = if start + row.len() < text.len() {
        row.strip_suffix('\r').unwrap_or(row)
    } else {
        row
    };
    let mut units = column.checked_sub(1)? as usize;
    for (i, ch) in row.char_indices() {
        if units == 0 {
            return Some(start + i);
        }
        units = units.checked_sub(ch.len_utf16())?;
    }
    (units == 0).then_some(start + row.len())
}

pub fn checked_text(root: &Path, s: &Snapshot) -> io::Result<String> {
    if s.relative.is_absolute()
        || s.relative
            .to_str()
            .is_none_or(|v| v.chars().any(char::is_control))
    {
        return Err(invalid("Use a project-relative UTF-8 file name"));
    }
    let (_, path) = crate::document::checked_path(root, &root.join(&s.relative))?;
    let mut text = String::new();
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&path)?;
    if path.canonicalize()? != path {
        return Err(invalid("Project file moved"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        let current = fs::symlink_metadata(&path)?;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(invalid("Project file replaced"));
        }
    }
    if !file.metadata()?.is_file() {
        return Err(invalid("Choose a saved project file"));
    }
    file.take(2 * 1024 * 1024 + 1).read_to_string(&mut text)?;
    if text.len() > 2 * 1024 * 1024
        || text.contains('\0')
        || offset(&text, s.line, s.column).is_none()
        || offset(&text, s.end_line, s.end_column).is_none()
        || (s.line, s.column) > (s.end_line, s.end_column)
    {
        return Err(invalid(
            "Choose a valid UTF-16 position in a saved UTF-8 file up to 2 MiB",
        ));
    }
    Ok(text)
}

/// Used by explicit process tasks in other editors. Neither document text nor executable input is published.
pub fn send_position(args: &[std::ffi::OsString]) -> io::Result<()> {
    if !matches!(args.len(), 5 | 7) {
        return Err(invalid(
            "Expected ROOT EXCHANGE FILE LINE COLUMN [END_LINE END_COLUMN]",
        ));
    }
    let root = Path::new(&args[0]);
    if !root.is_absolute() {
        return Err(invalid("Use an absolute project path"));
    }
    let bridge = Bridge::new(root, Path::new(&args[1]))?;
    let path = Path::new(&args[2]);
    let relative = if path.is_absolute() {
        path.strip_prefix(root)
            .or_else(|_| path.strip_prefix(&bridge.root))
            .map_err(|_| invalid("File outside project"))?
            .to_owned()
    } else {
        path.to_owned()
    };
    let number = |index: usize| {
        args[index]
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("Use positive line and column numbers"))
    };
    let (line, column) = (number(3)?, number(4)?);
    let (end_line, end_column) = if args.len() == 7 {
        (number(5)?, number(6)?)
    } else {
        (line, column)
    };
    let snapshot = Snapshot {
        relative,
        line,
        column,
        end_line,
        end_column,
        diagnostics: vec![],
    };
    bridge.validate(&snapshot)?;
    checked_text(&bridge.root, &snapshot)?;
    bridge.publish(Side::External, &snapshot)
}

#[derive(PartialEq, Eq)]
pub struct CodeLocation {
    root: PathBuf,
    snapshot: Snapshot,
    program: PathBuf,
    editor: &'static str,
    key: u64,
    text: String,
}
impl CodeLocation {
    pub fn review(root: &Path, snapshot: Snapshot) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let editor = crate::layout::Program::Editor.load(&root)?;
        let name = match (editor, cfg!(windows)) {
            ("VS Code", false) => "code",
            ("VS Code", true) => "Code.exe",
            ("Cursor", false) => "cursor",
            ("Cursor", true) => "Cursor.exe",
            ("VSCodium", false) => "codium",
            ("VSCodium", true) => "VSCodium.exe",
            _ => return Err(invalid("Unknown editor")),
        };
        let program = crate::extensions::installed_program(&root, name)?;
        Self::at(root, snapshot, program, editor)
    }
    fn at(
        root: PathBuf,
        snapshot: Snapshot,
        program: PathBuf,
        editor: &'static str,
    ) -> io::Result<Self> {
        use crate::{
            extensions::{Kind, Tool},
            policy::{self, Action, Actor},
        };
        policy::check(&root, Action::External)?;
        policy::check_for(&root, Actor::Extension, Action::Transfer)?;
        let text = checked_text(&root, &snapshot)?;
        let key = Tool {
            name: editor.into(),
            kind: Kind::Code,
            executable: Some(program.clone()),
        }
        .selection_key()
        .ok_or_else(|| invalid("Editor unavailable"))?;
        Ok(Self {
            root,
            snapshot,
            program,
            editor,
            key,
            text,
        })
    }
    fn target(&self) -> String {
        let path = self.root.join(&self.snapshot.relative);
        let path = path.to_string_lossy();
        #[cfg(windows)]
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
        format!("{path}:{}:{}", self.snapshot.line, self.snapshot.column)
    }
    pub fn description(&self) -> String {
        format!(
            "{} · {} --goto {}",
            self.editor,
            self.program.display().to_string().escape_debug(),
            self.target().escape_debug()
        )
    }
    pub fn open(self, current: Snapshot) -> io::Result<()> {
        if Self::review(&self.root, current)? != self {
            return Err(invalid("File, cursor or editor changed. Review again."));
        }
        let mut child = std::process::Command::new(&self.program)
            .arg("--goto")
            .arg(self.target())
            .current_dir(&self.root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

impl Bridge {
    pub fn validate_snapshot(&self, snapshot: &Snapshot) -> io::Result<()> {
        self.validate(snapshot)
    }
    pub fn new(root: &Path, folder: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() || !folder.is_absolute() {
            return Err(invalid("Expected an absolute bridge folder and project"));
        }
        let folder = folder.canonicalize()?;
        if !folder.is_dir() || folder == root || folder.starts_with(&root) {
            return Err(invalid("Bridge folder must be outside the project"));
        }
        Ok(Self { root, folder })
    }
    fn file(&self, side: Side) -> PathBuf {
        self.folder.join(format!(
            "{}-{:016x}.json",
            side.name(),
            crate::usage::project_id(&self.root) as u64
        ))
    }
    fn validate(&self, s: &Snapshot) -> io::Result<()> {
        if s.relative.is_absolute()
            || s.relative.components().next().is_none()
            || !s
                .relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid("Use a project-relative file"));
        }
        let full = self.root.join(&s.relative);
        if !full.is_file() || full.canonicalize()? != full {
            return Err(invalid("File moved outside project"));
        }
        if s.line == 0
            || s.column == 0
            || s.end_line < s.line
            || (s.end_line == s.line && s.end_column < s.column)
            || s.end_column == 0
            || s.diagnostics.len() > 64
        {
            return Err(invalid("Invalid selection or diagnostic count"));
        }
        for d in &s.diagnostics {
            if crate::memory::sensitive(&d.message)
                || d.line == 0
                || d.column == 0
                || d.message.len() > 2048
                || d.message
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                || !matches!(d.severity.as_str(), "error" | "warning" | "info" | "hint")
            {
                return Err(invalid("Invalid diagnostic"));
            }
        }
        Ok(())
    }
    pub fn publish(&self, side: Side, s: &Snapshot) -> io::Result<()> {
        crate::policy::check(&self.root, crate::policy::Action::Transfer)?;
        self.validate(s)?;
        let relative = s
            .relative
            .to_str()
            .ok_or_else(|| invalid("Non-UTF8 path"))?;
        let data = json!({"version":1,"project":crate::usage::project_id(&self.root),"relative":relative,"line":s.line,"column":s.column,"end_line":s.end_line,"end_column":s.end_column,"diagnostics":s.diagnostics.iter().map(|d|json!({"line":d.line,"column":d.column,"severity":d.severity,"message":d.message})).collect::<Vec<_>>()});
        let bytes = data.to_string();
        if bytes.len() > 128 * 1024 {
            return Err(invalid("Bridge payload too large"));
        }
        let file = self.file(side);
        if file.is_symlink() {
            return Err(invalid("Bridge file is a symlink"));
        }
        let temp = self.folder.join(format!(
            ".bridge-{}-{}.tmp",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        let result = (|| -> io::Result<()> {
            let mut options = fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut out = options.open(&temp)?;
            out.write_all(bytes.as_bytes())?;
            out.sync_all()?;
            drop(out);
            fs::rename(&temp, &file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
    pub fn read(&self, side: Side) -> io::Result<Snapshot> {
        let file = self.file(side);
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 128 * 1024 {
            return Err(invalid("Invalid bridge file"));
        }
        let opened = fs::File::open(file)?;
        if opened.metadata()?.len() > 128 * 1024 {
            return Err(invalid("Bridge file changed"));
        }
        let data: Value =
            serde_json::from_reader(opened.take(128 * 1024 + 1)).map_err(io::Error::other)?;
        if data["version"] != 1 || data["project"] != crate::usage::project_id(&self.root) {
            return Err(invalid("Bridge project mismatch"));
        }
        let number = |name: &str| -> io::Result<u32> {
            data[name]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| invalid("Invalid position"))
        };
        let diagnostics = data["diagnostics"]
            .as_array()
            .ok_or_else(|| invalid("Missing diagnostics"))?
            .iter()
            .map(|v| {
                Ok(Diagnostic {
                    line: v["line"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("Invalid diagnostic line"))?,
                    column: v["column"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("Invalid diagnostic column"))?,
                    severity: v["severity"]
                        .as_str()
                        .ok_or_else(|| invalid("Invalid severity"))?
                        .into(),
                    message: v["message"]
                        .as_str()
                        .ok_or_else(|| invalid("Invalid message"))?
                        .into(),
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let s = Snapshot {
            relative: PathBuf::from(
                data["relative"]
                    .as_str()
                    .ok_or_else(|| invalid("Invalid file"))?,
            ),
            line: number("line")?,
            column: number("column")?,
            end_line: number("end_line")?,
            end_column: number("end_column")?,
            diagnostics,
        };
        self.validate(&s)?;
        Ok(s)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn position_command_preserves_utf16_boundaries_and_rejects_stale_targets() {
        let tmp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-code-location-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        let root = tmp.join("project");
        let folder = tmp.join("exchange");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&folder).unwrap();
        let file = root.join("테 스트.rs");
        fs::write(&file, "가😀문자\r\nsecond line").unwrap();
        let mut args = vec![
            root.clone().into_os_string(),
            folder.clone().into_os_string(),
            file.clone().into_os_string(),
            "1".into(),
            "4".into(),
            "2".into(),
            "3".into(),
        ];
        send_position(&args).unwrap();
        #[cfg(unix)]
        {
            let alias = tmp.join("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            args[0] = alias.into_os_string();
            send_position(&args).unwrap();
            args[0] = root.clone().into_os_string();
        }
        let bridge = Bridge::new(&root, &folder).unwrap();
        let position = bridge.read(Side::External).unwrap();
        assert_eq!(
            (
                position.line,
                position.column,
                position.end_line,
                position.end_column
            ),
            (1, 4, 2, 3)
        );
        assert!(
            !fs::read_to_string(bridge.file(Side::External))
                .unwrap()
                .contains("second line")
        );
        for invalid in ["0", "3", "99", "-2"] {
            args[4] = invalid.into();
            assert!(send_position(&args).is_err());
            assert_eq!(bridge.read(Side::External).unwrap(), position);
        }
        args[4] = "4".into();
        args[2] = folder.clone().into_os_string();
        assert!(send_position(&args).is_err());
        args[2] = "../outside.rs".into();
        assert!(send_position(&args).is_err());
        let program = std::env::current_exe().unwrap();
        let review =
            CodeLocation::at(root.clone(), position.clone(), program.clone(), "VS Code").unwrap();
        assert!(review.target().ends_with("테 스트.rs:1:4"));
        fs::write(&file, "가😀수정\r\nsecond line").unwrap();
        assert!(CodeLocation::at(root.clone(), position, program, "VS Code").unwrap() != review);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    #[ignore = "requires an explicitly selected VS Code CLI and a disposable editor workspace"]
    fn send_reviewed_cursor_to_installed_code() {
        let root = std::env::current_dir().unwrap();
        let path = root.join("Kitweft 위치.txt");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "Kitweft fixture\n안녕 🦀 test\n"
        );
        let snapshot = Snapshot {
            relative: "Kitweft 위치.txt".into(),
            line: 2,
            column: 6,
            end_line: 2,
            end_column: 6,
            diagnostics: vec![],
        };
        let plan = CodeLocation::review(&root, snapshot.clone()).unwrap();
        assert_eq!(
            plan.program,
            PathBuf::from(std::env::var_os("KITWEFT_TEST_CODE_BIN").unwrap())
                .canonicalize()
                .unwrap()
        );
        assert!(plan.target().ends_with("Kitweft 위치.txt:2:6"));
        plan.open(snapshot).unwrap();
    }

    #[test]
    fn project_bound_selection_and_diagnostics_roundtrip() {
        let base = std::env::temp_dir().join(format!("kw-ide-{}", std::process::id()));
        let root = base.join("root");
        let folder = base.join("exchange");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(root.join("main.rs"), "fn main(){}").unwrap();
        let bridge = Bridge::new(&root, &folder).unwrap();
        let s = Snapshot {
            relative: "main.rs".into(),
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 3,
            diagnostics: vec![Diagnostic {
                line: 1,
                column: 1,
                severity: "warning".into(),
                message: "Check".into(),
            }],
        };
        bridge.publish(Side::Kitweft, &s).unwrap();
        let mut secret = s.clone();
        secret.diagnostics[0].message = "TOKEN=example".into();
        assert!(bridge.publish(Side::Kitweft, &secret).is_err());
        assert_eq!(bridge.read(Side::Kitweft).unwrap(), s);
        assert!(bridge.read(Side::External).is_err());
        let mut multi = s.clone();
        multi.diagnostics[0].message = "expected\nfound\tvalue".into();
        bridge.publish(Side::External, &multi).unwrap();
        assert_eq!(bridge.read(Side::External).unwrap(), multi);
        let inside = root.join("exchange");
        assert!(Bridge::new(&root, &inside).is_err());
        assert!(!inside.exists());
        let mut bad = s.clone();
        bad.relative = "../other".into();
        assert!(bridge.publish(Side::External, &bad).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("main.rs"), root.join("alias.rs")).unwrap();
            bad.relative = "alias.rs".into();
            assert!(bridge.publish(Side::External, &bad).is_err());
        }
        fs::remove_dir_all(base).unwrap();
    }
}
