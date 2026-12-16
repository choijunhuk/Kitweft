use std::collections::VecDeque;

const MAX_LINES: usize = 1_000;
const MAX_COLUMNS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnostic {
    Permission,
    PortConflict,
    MissingCommand,
    MissingPath,
}

impl Diagnostic {
    pub fn from_excerpt(excerpt: &str) -> Vec<Self> {
        let output = excerpt.to_ascii_lowercase();
        [
            (
                Self::Permission,
                &["permission denied", "access is denied", "eacces"][..],
            ),
            (
                Self::PortConflict,
                &["address already in use", "eaddrinuse"][..],
            ),
            (
                Self::MissingCommand,
                &[
                    "command not found",
                    "not recognized as an internal or external command",
                    "is not recognized as the name of a cmdlet",
                ][..],
            ),
            (
                Self::MissingPath,
                &["no such file", "the system cannot find the path specified"][..],
            ),
        ]
        .into_iter()
        .filter_map(|(kind, patterns)| patterns.iter().any(|p| output.contains(p)).then_some(kind))
        .collect()
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Permission => "Check file permissions and the selected workspace",
            Self::PortConflict => "Check whether the port already has a listener",
            Self::MissingCommand => "Check the executable and PATH",
            Self::MissingPath => "Check the referenced path",
        }
    }
}

fn update_private_block(line: &str, active: &mut bool) {
    let lower = line.to_ascii_lowercase();
    if lower.contains("-----begin") {
        *active = true;
    }
    if lower.contains("-----end") {
        *active = false;
    }
}

#[derive(Default)]
enum Escape {
    #[default]
    None,
    Start,
    SkipFinal,
    SkipCsi,
    Csi(String),
    Osc,
    OscTerminator,
}

/// Bounded, plain-text view of terminal output. It is not a full terminal emulator.
pub struct Transcript {
    lines: VecDeque<String>,
    column: usize,
    row_len: usize,
    utf8: Vec<u8>,
    escape: Escape,
    private_at_start: bool,
    multiplexed: bool,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            lines: VecDeque::from([String::new()]),
            column: 0,
            row_len: 0,
            utf8: Vec::new(),
            escape: Escape::None,
            private_at_start: false,
            multiplexed: false,
        }
    }
}

impl Transcript {
    pub fn multiplexed() -> Self {
        Self {
            multiplexed: true,
            ..Self::default()
        }
    }
    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }

    pub fn matching_lines(&self, query: &str) -> Vec<usize> {
        if query.is_empty() {
            return Vec::new();
        }
        let query = query.to_lowercase();
        self.lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| line.to_lowercase().contains(&query).then_some(index))
            .collect()
    }

    pub fn analysis_excerpt(&self) -> String {
        let mut private_block = self.private_at_start;
        let mut safe = Vec::new();
        for line in &self.lines {
            let lower = line.to_ascii_lowercase();
            let begin = lower.contains("-----begin");
            let end = lower.contains("-----end");
            if begin {
                private_block = true;
            }
            let credential_url = lower.split("://").skip(1).any(|after| {
                let authority = after
                    .split(|ch: char| ch == '/' || ch == '?' || ch == '#' || ch.is_whitespace())
                    .next()
                    .unwrap_or("");
                authority
                    .rsplit_once('@')
                    .is_some_and(|(user, _)| user.contains(':'))
            });
            let sensitive = private_block
                || credential_url
                || [
                    "password",
                    "passwd",
                    "secret",
                    "token",
                    "api_key",
                    "apikey",
                    "authorization",
                    "bearer ",
                    "private key",
                    "-----end",
                    "ghp_",
                    "github_pat_",
                    "sk-",
                    "xoxb-",
                    "akia",
                ]
                .iter()
                .any(|marker| lower.contains(marker));
            safe.push(if sensitive {
                "[redacted sensitive line]"
            } else {
                line.as_str()
            });
            if end {
                private_block = false;
            }
        }
        let mut selected = Vec::new();
        let mut size = 0;
        for line in safe
            .into_iter()
            .rev()
            .filter(|line| !line.trim().is_empty())
            .take(24)
        {
            let text = line.chars().take(220).collect::<String>();
            if size + text.len() + 1 > 4096 {
                break;
            }
            size += text.len() + 1;
            selected.push(text);
        }
        selected.reverse();
        selected.join("\n")
    }

    pub fn diagnostic_hints(&self) -> Vec<&'static str> {
        Diagnostic::from_excerpt(&self.analysis_excerpt())
            .into_iter()
            .map(Diagnostic::hint)
            .collect()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if !self.utf8.is_empty() || byte >= 0x80 && matches!(self.escape, Escape::None) {
                if byte & 0b1100_0000 == 0b1000_0000 || self.utf8.is_empty() {
                    self.utf8.push(byte);
                    let expected = match self.utf8[0] {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => 0,
                    };
                    if expected == 0 {
                        self.utf8.clear();
                        self.put('�');
                    } else if self.utf8.len() == expected {
                        let ch = std::str::from_utf8(&self.utf8)
                            .ok()
                            .and_then(|value| value.chars().next())
                            .unwrap_or('�');
                        self.utf8.clear();
                        self.put(ch);
                    }
                    continue;
                }
                self.utf8.clear();
                self.put('�');
                if byte >= 0x80 {
                    self.push(&[byte]);
                    continue;
                }
            }
            match &mut self.escape {
                Escape::None => match byte {
                    0x1b => self.escape = Escape::Start,
                    b'\n' => self.new_line(),
                    b'\r' => self.column = 0,
                    0x08 => self.column = self.column.saturating_sub(1),
                    b'\t' => {
                        let count = 8 - self.column % 8;
                        for _ in 0..count {
                            self.put(' ');
                        }
                    }
                    0x20..=0x7e => self.put(byte as char),
                    _ => {}
                },
                Escape::Start => {
                    self.escape = match byte {
                        0x20..=0x2f => Escape::SkipFinal,
                        b'[' => Escape::Csi(String::new()),
                        b']' => Escape::Osc,
                        _ => Escape::None,
                    };
                }
                Escape::SkipCsi => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.escape = Escape::None
                    }
                }
                Escape::SkipFinal => {
                    if (0x30..=0x7e).contains(&byte) {
                        self.escape = Escape::None
                    }
                }
                Escape::Csi(params) => {
                    if (0x40..=0x7e).contains(&byte) {
                        let params = std::mem::take(params);
                        self.escape = Escape::None;
                        self.csi(byte, &params);
                    } else if params.len() >= 32 {
                        self.escape = Escape::SkipCsi;
                    } else if params.len() < 32 && (0x20..=0x3f).contains(&byte) {
                        params.push(byte as char);
                    } else {
                        self.escape = Escape::None;
                    }
                }
                Escape::Osc => match byte {
                    0x07 => self.escape = Escape::None,
                    0x1b => self.escape = Escape::OscTerminator,
                    _ => {}
                },
                Escape::OscTerminator => {
                    self.escape = if byte == b'\\' {
                        Escape::None
                    } else {
                        Escape::Osc
                    };
                }
            }
        }
    }

    fn put(&mut self, ch: char) {
        let row = self.lines.back_mut().expect("transcript keeps one row");
        if self.column >= MAX_COLUMNS {
            return;
        }
        while self.row_len < self.column {
            row.push(' ');
            self.row_len += 1;
        }
        if self.column < self.row_len {
            let start = row.char_indices().nth(self.column).unwrap().0;
            let end = row
                .char_indices()
                .nth(self.column + 1)
                .map_or(row.len(), |(i, _)| i);
            row.replace_range(start..end, &ch.to_string());
        } else {
            row.push(ch);
            self.row_len += 1;
        }
        self.column += 1;
    }

    fn new_line(&mut self) {
        if self.lines.len() == MAX_LINES
            && let Some(removed) = self.lines.pop_front()
        {
            update_private_block(&removed, &mut self.private_at_start);
        }
        self.lines.push_back(String::new());
        self.column = 0;
        self.row_len = 0;
    }

    fn csi(&mut self, command: u8, params: &str) {
        let count = params
            .split(';')
            .next()
            .unwrap_or("")
            .parse::<usize>()
            .unwrap_or(0);
        match command {
            b'K' => {
                let row = self.lines.back_mut().unwrap();
                match count {
                    0 => {
                        let end = row
                            .char_indices()
                            .nth(self.column)
                            .map_or(row.len(), |(i, _)| i);
                        row.truncate(end);
                        self.row_len = self.column.min(self.row_len);
                    }
                    1 => {
                        let end = row
                            .char_indices()
                            .nth(self.column + 1)
                            .map_or(row.len(), |(i, _)| i);
                        row.replace_range(
                            ..end,
                            &" ".repeat(self.column.saturating_add(1).min(MAX_COLUMNS)),
                        );
                        self.row_len = row.chars().count();
                    }
                    2 => {
                        row.clear();
                        self.column = 0;
                        self.row_len = 0;
                    }
                    _ => {}
                }
            }
            // A tmux client repaints and clears its alternate screen on detach.
            // Preserve the bounded transcript when it moves to another display row.
            b'H' | b'f' | b'J' if self.multiplexed => {
                if self.row_len > 0 {
                    self.new_line();
                }
            }
            b'J' if count == 2 => {
                for line in &self.lines {
                    update_private_block(line, &mut self.private_at_start);
                }
                self.lines.clear();
                self.lines.push_back(String::new());
                self.column = 0;
                self.row_len = 0;
            }
            b'C' => self.column = (self.column.saturating_add(count.max(1))).min(MAX_COLUMNS),
            b'D' => self.column = self.column.saturating_sub(count.max(1)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplexed_repaint_preserves_output_on_detach() {
        let mut text = Transcript::multiplexed();
        text.push("한글\x1b[4;1Hdone\x1b[2J[exited]".as_bytes());
        assert_eq!(
            text.lines().iter().map(String::as_str).collect::<Vec<_>>(),
            ["한글", "done", "[exited]"]
        );
    }
    #[test]
    fn search_uses_visible_bounded_lines() {
        let mut text = Transcript::default();
        text.push("첫줄\nError: 실패\nerror: 다시".as_bytes());
        assert_eq!(text.matching_lines("ERROR"), vec![1, 2]);
        assert_eq!(text.matching_lines("실패"), vec![1]);
        assert!(text.matching_lines("").is_empty());
        for _ in 0..MAX_LINES {
            text.push(b"\n");
        }
        assert!(text.matching_lines("ERROR").is_empty());
    }
    #[test]
    fn analysis_excerpt_is_bounded_and_redacts_sensitive_lines() {
        let mut text = Transcript::default();
        text.push(b"error: build failed\nAuthorization: Bearer abc123\npassword=hidden\n");
        let excerpt = text.analysis_excerpt();
        assert!(excerpt.contains("error: build failed"));
        assert!(!excerpt.contains("abc123"));
        assert!(!excerpt.contains("hidden"));
        assert_eq!(excerpt.matches("[redacted sensitive line]").count(), 2);
        for _ in 0..100 {
            let mut line = vec![b'x'; 250];
            line.push(b'\n');
            text.push(&line);
        }
        text.push(b"latest diagnostic marker\n");
        assert!(text.analysis_excerpt().len() <= 4096);
        assert!(text.analysis_excerpt().lines().count() <= 24);
        assert!(text.analysis_excerpt().contains("latest diagnostic marker"));
    }
    #[test]
    fn analysis_hides_pem_body_url_credentials_and_unlabelled_tokens() {
        let mut text = Transcript::default();
        text.push(b"-----BEGIN PRIVATE KEY-----\nBASE64BODY123\n-----END PRIVATE KEY-----\npostgres://app:s3cr3t@db:5432 failed\ngithub_pat_privatevalue\nsk-privatevalue\nordinary failure\n");
        let excerpt = text.analysis_excerpt();
        for secret in [
            "BASE64BODY123",
            "s3cr3t",
            "github_pat_privatevalue",
            "sk-privatevalue",
        ] {
            assert!(!excerpt.contains(secret), "{excerpt}");
        }
        assert!(excerpt.contains("ordinary failure"));
        let mut overflow = Transcript::default();
        overflow.push(b"-----BEGIN PRIVATE KEY-----\n");
        for _ in 0..MAX_LINES {
            overflow.push(b"BASE64BODY123\n");
        }
        assert!(!overflow.analysis_excerpt().contains("BASE64BODY123"));
    }
    #[test]
    fn local_hints_use_redacted_excerpt() {
        let mut text = Transcript::default();
        text.push(b"permission denied\naddress already in use\npassword=command not found\n");
        assert_eq!(text.diagnostic_hints().len(), 2);
        assert_eq!(
            Diagnostic::from_excerpt(&text.analysis_excerpt()),
            vec![Diagnostic::Permission, Diagnostic::PortConflict]
        );
        assert_eq!(
            Diagnostic::from_excerpt("EADDRINUSE: address already in use\ncommand not found"),
            vec![Diagnostic::PortConflict, Diagnostic::MissingCommand]
        );
        assert_eq!(
            Diagnostic::from_excerpt("The system cannot find the path specified"),
            vec![Diagnostic::MissingPath]
        );
        assert!(Diagnostic::from_excerpt("run ./unknown.sh").is_empty());
    }

    #[test]
    fn long_color_and_character_set_escapes_do_not_leak() {
        let mut text = Transcript::default();
        text.push(b"\x1b(Bhi\x1b[38;2;255;255;255;48;2;255;255;255mX");
        assert_eq!(text.lines()[0], "hiX");
    }

    #[test]
    fn split_utf8_and_controls() {
        let mut text = Transcript::default();
        text.push(b"Ready ");
        let bytes = "한글🦀".as_bytes();
        for byte in bytes {
            text.push(&[*byte]);
        }
        text.push(b"\rDone\x1b[K\n\x1b]0;hidden\x07next\x1b[31m!\x1b[0m");
        assert_eq!(text.lines()[0], "Done");
        assert_eq!(text.lines()[1], "next!");
    }

    #[test]
    fn backspace_tab_erase_and_bounds() {
        let mut text = Transcript::default();
        text.push(b"abc\x08X\tq\x1b[2Kok\nline\x1b[2Jlast");
        assert_eq!(
            text.lines().iter().map(String::as_str).collect::<Vec<_>>(),
            ["last"]
        );
        for _ in 0..MAX_LINES + 4 {
            text.push(b"\n");
        }
        text.push(&vec![b'x'; MAX_COLUMNS + 4]);
        assert_eq!(text.lines().len(), MAX_LINES);
        assert_eq!(text.lines().back().unwrap().len(), MAX_COLUMNS);
    }

    #[test]
    fn cursor_motion_and_invalid_utf8() {
        let mut text = Transcript::default();
        text.push(b"ab\x1b[2CX\rY");
        assert_eq!(text.lines()[0], "Yb  X");
        text.push(b"\xff\xc3A");
        assert_eq!(text.lines()[0], "Y��AX");
    }
}
