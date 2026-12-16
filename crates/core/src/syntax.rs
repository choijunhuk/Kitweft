//! Optional, explicitly launched Tree-sitter CLI highlighting for a trusted saved file.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
struct OutputFile(PathBuf);
impl Drop for OutputFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn private_output() -> io::Result<(OutputFile, File)> {
    for n in 0..8 {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "kitweft-syntax-{}-{stamp}-{n}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((OutputFile(path), file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Could not create private syntax output"))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub color: u32,
}
const LIMIT: u64 = 2 * 1024 * 1024;
fn parse(source: &str, bytes: &[u8]) -> io::Result<Vec<Span>> {
    let mut plain = Vec::with_capacity(source.len());
    let mut spans = Vec::new();
    let mut at = 0;
    let mut color = 0xd9e1ebu32;
    let mut start = 0;
    while at < bytes.len() {
        if bytes[at] == 0x1b {
            if bytes.get(at + 1) != Some(&b'[') {
                return Err(io::Error::other("Unsupported Tree-sitter control sequence"));
            }
            let end = (at + 2..bytes.len().min(at + 34))
                .find(|&i| bytes[i] == b'm')
                .ok_or_else(|| io::Error::other("Invalid Tree-sitter color code"))?;
            let params = std::str::from_utf8(&bytes[at + 2..end]).map_err(io::Error::other)?;
            push_span(&mut spans, start, plain.len(), color);
            color = ansi_color(params, color)?;
            start = plain.len();
            at = end + 1;
        } else {
            plain.push(bytes[at]);
            at += 1;
        }
        if plain.len() > source.len() || spans.len() > source.len() {
            return Err(io::Error::other("Tree-sitter output too large"));
        }
    }
    push_span(&mut spans, start, plain.len(), color);
    if plain != source.as_bytes() {
        return Err(io::Error::other(
            "Tree-sitter output did not match saved source",
        ));
    }
    if spans
        .iter()
        .any(|s| !source.is_char_boundary(s.range.start) || !source.is_char_boundary(s.range.end))
    {
        return Err(io::Error::other(
            "Tree-sitter colors split a UTF-8 character",
        ));
    }
    Ok(spans)
}
fn push_span(spans: &mut Vec<Span>, start: usize, end: usize, color: u32) {
    if end <= start {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.color == color
        && last.range.end == start
    {
        last.range.end = end;
    } else {
        spans.push(Span {
            range: start..end,
            color,
        });
    }
}
fn ansi_color(params: &str, current: u32) -> io::Result<u32> {
    const BASIC: [u32; 8] = [
        0x303030, 0xc95f5f, 0x87b974, 0xd6b66d, 0x7499cf, 0xa887d1, 0x70b7bd, 0xd9e1eb,
    ];
    const BRIGHT: [u32; 8] = [
        0x666666, 0xff8888, 0xa9e39a, 0xf4d985, 0x9fc1f5, 0xcba5f5, 0x91dce2, 0xffffff,
    ];
    let values = params
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u16>().map_err(io::Error::other))
        .collect::<io::Result<Vec<_>>>()?;
    if values.is_empty() {
        return Ok(0xd9e1eb);
    }
    let mut color = current;
    let mut i = 0;
    while i < values.len() {
        let n = values[i];
        if n == 0 {
            color = 0xd9e1eb;
            i += 1;
        } else if n == 38
            && values.get(i + 1) == Some(&2)
            && values
                .get(i + 2..i + 5)
                .is_some_and(|v| v.iter().all(|x| *x <= 255))
        {
            color = ((values[i + 2] as u32) << 16)
                | ((values[i + 3] as u32) << 8)
                | values[i + 4] as u32;
            i += 5;
        } else if n == 38
            && values.get(i + 1) == Some(&5)
            && values.get(i + 2).is_some_and(|x| *x <= 255)
        {
            let v = values[i + 2] as u32;
            color = if v < 8 {
                BASIC[v as usize]
            } else if v < 16 {
                BRIGHT[(v - 8) as usize]
            } else if v < 232 {
                let v = v - 16;
                let cube = |x: u32| if x == 0 { 0 } else { 55 + x * 40 };
                (cube(v / 36) << 16) | (cube((v / 6) % 6) << 8) | cube(v % 6)
            } else {
                let g = (v - 232) * 10 + 8;
                (g << 16) | (g << 8) | g
            };
            i += 3;
        } else if n == 38 {
            break;
        } else if n == 48 || n == 58 {
            i += match values.get(i + 1) {
                Some(2) if i + 5 <= values.len() => 5,
                Some(5) if i + 3 <= values.len() => 3,
                _ => values.len() - i,
            };
        } else if n == 39 {
            color = 0xd9e1eb;
            i += 1;
        } else if (90..=97).contains(&n) {
            color = BRIGHT[(n - 90) as usize];
            i += 1;
        } else if (30..=37).contains(&n) {
            color = BASIC[(n - 30) as usize];
            i += 1;
        } else {
            i += 1;
        }
    }
    Ok(color)
}
pub fn runs_for_line(spans: &[Span], range: Range<usize>) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    let mut cursor = range.start;
    for span in &spans[spans.partition_point(|span| span.range.end <= range.start)..] {
        if span.range.start >= range.end {
            break;
        }
        if span.range.start > cursor {
            out.push((span.range.start.min(range.end) - cursor, 0xd9e1eb));
            cursor = span.range.start.min(range.end)
        }
        let end = span.range.end.min(range.end);
        if end > cursor {
            out.push((end - cursor, span.color));
            cursor = end
        }
        if cursor == range.end {
            break;
        }
    }
    if cursor < range.end {
        out.push((range.end - cursor, 0xd9e1eb))
    }
    out
}
fn read_source(path: &Path) -> io::Result<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    let too_large = || io::Error::other("Tree-sitter file limit is 2 MiB");
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(too_large());
    }
    let mut source = String::new();
    file.take(LIMIT + 1).read_to_string(&mut source)?;
    if source.len() as u64 > LIMIT {
        return Err(too_large());
    }
    Ok(source)
}

pub fn highlight(
    root: &Path,
    path: &Path,
    expected: &str,
    trusted: bool,
    timeout: Duration,
) -> io::Result<Vec<Span>> {
    highlight_with(root, path, expected, trusted, timeout, "tree-sitter")
}
fn highlight_with(
    root: &Path,
    path: &Path,
    expected: &str,
    trusted: bool,
    timeout: Duration,
    program: &str,
) -> io::Result<Vec<Span>> {
    if !trusted {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Trust the project before launching Tree-sitter",
        ));
    }
    if timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Timeout required",
        ));
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Timeout too large"))?;
    let (root, path) = crate::document::checked_path(root, path)?;
    let source = read_source(&path)?;
    if source != expected {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "File changed outside the editor",
        ));
    }
    crate::policy::check(&root, crate::policy::Action::External)?;
    let program = if program == "tree-sitter" {
        crate::extensions::installed_program(
            &root,
            if cfg!(windows) {
                "tree-sitter.exe"
            } else {
                "tree-sitter"
            },
        )?
    } else {
        PathBuf::from(program)
    };
    let (output, output_file) = private_output()?;
    let mut command = Command::new(program);
    command
        .arg("highlight")
        .arg(&path)
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output_file))
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let group = child.id() as i32;
    loop {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let exited = {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let code = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id(),
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if code != 0 {
                let error = io::Error::last_os_error();
                unsafe { libc::kill(-group, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            info.si_signo != 0
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let exited = child.try_wait()?.is_some();
        if exited {
            #[cfg(unix)]
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
            let status = child.wait()?;
            let mut bytes = Vec::new();
            File::open(&output.0)?
                .take(LIMIT * 5 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT * 5 {
                return Err(io::Error::other("Tree-sitter output limit exceeded"));
            }
            if !status.success() {
                return Err(io::Error::other("Tree-sitter highlighting failed"));
            }
            crate::document::checked_path(&root, &path)?;
            if read_source(&path)? != source {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "File changed during highlighting",
                ));
            }
            return parse(&source, &bytes);
        }
        if fs::metadata(&output.0).is_ok_and(|m| m.len() > LIMIT * 5) {
            #[cfg(unix)]
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("Tree-sitter output limit exceeded"));
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Tree-sitter timed out",
            ));
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ansi_matches_exact_utf8_and_rejects_extra_output() {
        assert_eq!(ansi_color("0;38;2;1;2;3", 0).unwrap(), 0x010203);
        assert_eq!(ansi_color("38;2;1;2;3;0", 0).unwrap(), 0xd9e1eb);
        assert_eq!(ansi_color("48;5;33", 0x123456).unwrap(), 0x123456);
        assert_eq!(ansi_color("38;2;300;31;0", 0x123456).unwrap(), 0x123456);
        assert_eq!(ansi_color("39", 0).unwrap(), 0xd9e1eb);
        assert_eq!(ansi_color("58;5;31", 0x123456).unwrap(), 0x123456);
        assert_eq!(ansi_color("58;2;0;0;0", 0x123456).unwrap(), 0x123456);
        assert_eq!(
            ansi_color("38;5;1", 0).unwrap(),
            ansi_color("31", 0).unwrap()
        );
        assert_eq!(
            ansi_color("38;5;9", 0).unwrap(),
            ansi_color("91", 0).unwrap()
        );
        let spans = parse("fn 🦀", b"\x1b[31mfn \x1b[0m\xf0\x9f\xa6\x80").unwrap();
        assert_eq!(spans.iter().map(|s| s.range.len()).sum::<usize>(), 7);
        assert!(parse("a", b"other").is_err());
        assert!(parse("🦀", b"\xf0\x9f\x1b[31m\xa6\x80").is_err());
        assert_eq!(
            runs_for_line(&spans, 0..7)
                .iter()
                .map(|r| r.0)
                .sum::<usize>(),
            7
        );
    }
    #[test]
    fn oversize_file_is_refused_before_cli_lookup() {
        let path = std::env::temp_dir().join(format!("kw-huge-syntax-{}.rs", std::process::id()));
        let file = File::create_new(&path).unwrap();
        file.set_len(LIMIT + 1).unwrap();
        drop(file);
        assert!(
            read_source(&path)
                .unwrap_err()
                .to_string()
                .contains("2 MiB")
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "requires an installed Tree-sitter CLI and configured Rust grammar"]
    fn installed_tree_sitter_rust_highlights_utf8_and_exact_endings() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-real-syntax-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("한 글[1].rs");
        for end in ["", "\n", "\r\n", "\n\n"] {
            let source = format!("fn main() {{ println!(\"안녕 🦀\"); }}{end}");
            fs::write(&path, &source).unwrap();
            let spans = highlight(&root, &path, &source, true, Duration::from_secs(10)).unwrap();
            assert_eq!(
                spans.iter().map(|span| span.range.len()).sum::<usize>(),
                source.len()
            );
            let keyword = spans
                .iter()
                .find(|span| source[span.range.clone()].contains("fn"))
                .unwrap();
            let string = spans
                .iter()
                .find(|span| source[span.range.clone()].contains("안녕 🦀"))
                .unwrap();
            assert_ne!(keyword.color, string.color);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_policy_blocks_highlighting_before_spawn() {
        let key = "KITWEFT_POLICY_SYNTAX_ROOT";
        if let Some(dir) = std::env::var_os(key) {
            let root = PathBuf::from(dir);
            let err = highlight_with(
                &root,
                &root.join("main.rs"),
                "fn main() {}",
                true,
                Duration::from_secs(1),
                "missing-policy-fixture",
            )
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
            return;
        }
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-syntax-policy-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("workspace");
        let rules = dir.join(".kitweft/policies");
        fs::create_dir_all(&rules).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main.rs"), "fn main() {}").unwrap();
        let filename = format!("{}.json", crate::usage::project_id(&root));
        fs::write(
            rules.join(filename),
            serde_json::json!({"version":1,"root":root,"blocked":["external"]}).to_string(),
        )
        .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .env(key, &root)
            .env("HOME", &dir)
            .env("USERPROFILE", &dir)
            .args([
                "--exact",
                "syntax::tests::project_policy_blocks_highlighting_before_spawn",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
    }

    #[test]
    fn trust_gate_does_not_launch() {
        assert_eq!(
            highlight_with(
                Path::new("/tmp"),
                Path::new("/tmp/absent.rs"),
                "",
                false,
                Duration::from_secs(1),
                "absent"
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::PermissionDenied
        )
    }
    #[test]
    fn many_short_color_spans_fit_within_source_limit() {
        let mut bytes = Vec::new();
        for _ in 0..100001 {
            bytes.extend_from_slice(b"\x1b[31ma\x1b[32mb");
        }
        let source = "ab".repeat(100001);
        assert!(parse(&source, &bytes).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn mock_cli_highlights_saved_file_without_network() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "kw-syntax-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let source = root.join("main.rs");
        std::fs::write(&source, "fn 🦀").unwrap();
        let mock = root.join("mock-cli");
        std::fs::write(&mock, "#!/bin/sh\nprintf '\\033[31mfn \\033[0m🦀'").unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = highlight_with(
            &root,
            &source,
            "fn 🦀",
            true,
            Duration::from_secs(2),
            mock.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(
            highlight_with(
                &root,
                &source,
                "fn 🦀",
                true,
                Duration::MAX,
                mock.to_str().unwrap()
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(result.iter().map(|s| s.range.len()).sum::<usize>(), 7);
        assert_eq!(
            highlight_with(
                &root,
                &source,
                "old",
                true,
                Duration::from_secs(2),
                mock.to_str().unwrap()
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::AlreadyExists
        );
        std::fs::write(&mock, "#!/bin/sh\nprintf wrong").unwrap();
        assert!(
            highlight_with(
                &root,
                &source,
                "fn 🦀",
                true,
                Duration::from_secs(2),
                mock.to_str().unwrap()
            )
            .is_err()
        );
        std::fs::write(&mock, "#!/bin/sh\nsleep 2\nprintf 'fn 🦀'").unwrap();
        assert_eq!(
            highlight_with(
                &root,
                &source,
                "fn 🦀",
                true,
                Duration::from_millis(50),
                mock.to_str().unwrap()
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::TimedOut
        );
        std::fs::write(&mock, "#!/bin/sh\nsleep 3 &\nprintf 'fn 🦀'").unwrap();
        let started = Instant::now();
        assert!(
            highlight_with(
                &root,
                &source,
                "fn 🦀",
                true,
                Duration::from_secs(2),
                mock.to_str().unwrap()
            )
            .is_ok()
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        std::fs::remove_dir_all(root).unwrap();
    }
}
