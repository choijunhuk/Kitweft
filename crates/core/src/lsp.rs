use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_DOCUMENT: u64 = 2 * 1024 * 1024;
const MAX_FRAME: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: u32,
    pub column: u32,
    pub severity: u32,
    pub message: String,
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Clone, Debug)]
pub enum Navigation {
    Definition,
    References,
    Completion,
    Rename(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub range: std::ops::Range<usize>,
    pub insert: String,
}

pub enum Lookup {
    Locations(crate::search::Matches),
    Completions(Vec<Suggestion>),
    Rename(Rename),
}

#[derive(Debug)]
pub struct Rename {
    pub original: String,
    pub replacement: String,
    pub rows: Vec<usize>,
    pub updated: String,
    pub before: String,
}

fn plan_rename(edit: &Value, uri: &str, source: &str, name: &str) -> io::Result<Rename> {
    let invalid =
        || io::Error::other("Rename requires a single file with nonoverlapping identifier edits");
    let edits = match (edit.get("changes"), edit.get("documentChanges")) {
        (Some(changes), None) => {
            let changes = changes.as_object().ok_or_else(invalid)?;
            if changes.len() != 1 {
                return Err(invalid());
            }
            let (target, rows) = changes.iter().next().ok_or_else(invalid)?;
            if !same_file_uri(target, uri) {
                return Err(invalid());
            }
            rows.as_array().ok_or_else(invalid)?
        }
        (None, Some(changes)) => {
            let [entry] = changes.as_array().ok_or_else(invalid)?.as_slice() else {
                return Err(invalid());
            };
            if entry.get("kind").is_some()
                || !entry["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|target| same_file_uri(target, uri))
                || !(entry["textDocument"]["version"].is_null()
                    || entry["textDocument"]["version"] == 1)
            {
                return Err(invalid());
            }
            entry["edits"].as_array().ok_or_else(invalid)?
        }
        _ => return Err(invalid()),
    };
    if edits.is_empty() || edits.len() > 500 {
        return Err(invalid());
    }
    let lines = source.split_inclusive('\n').collect::<Vec<_>>();
    let mut ranges = Vec::with_capacity(edits.len());
    let mut rows = Vec::new();
    let mut original = None;
    for item in edits {
        if item["newText"] != name || item.get("annotationId").is_some() {
            return Err(invalid());
        }
        let r = &item["range"];
        let row = usize::try_from(r["start"]["line"].as_u64().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        if r["end"]["line"] != r["start"]["line"] {
            return Err(invalid());
        }
        let line = lines
            .get(row)
            .ok_or_else(invalid)?
            .trim_end_matches(['\r', '\n']);
        let base = line.as_ptr() as usize - source.as_ptr() as usize;
        let at =
            |side: &str| byte_column(line, r[side]["character"].as_u64()?).map(|col| base + col);
        let range = at("start").ok_or_else(invalid)?..at("end").ok_or_else(invalid)?;
        let old = source.get(range.clone()).ok_or_else(invalid)?;
        if old.is_empty()
            || !old.chars().all(|c| c.is_alphanumeric() || c == '_')
            || original.is_some_and(|prev| prev != old)
        {
            return Err(invalid());
        }
        original = Some(old);
        rows.push(row + 1);
        ranges.push(range);
    }
    ranges.sort_by_key(|r| r.start);
    rows.sort_unstable();
    let updated = crate::document::splice_many(source, &ranges, name).ok_or_else(invalid)?;
    Ok(Rename {
        original: original.unwrap().into(),
        replacement: name.into(),
        before: source.to_owned(),
        updated,
        rows,
    })
}

fn suggestions(value: &Value, source: &str, cursor: usize) -> Vec<Suggestion> {
    let Some(before) = source.get(..cursor) else {
        return Vec::new();
    };
    let row = before.bytes().filter(|b| *b == b'\n').count() as u64;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = source[line_start..]
        .split('\n')
        .next()
        .unwrap_or("")
        .trim_end_matches('\r');
    let prefix_start = before
        .char_indices()
        .rev()
        .find(|(_, c)| !c.is_alphanumeric() && *c != '_')
        .map_or(0, |(i, c)| i + c.len_utf8());
    let prefix = &source[prefix_start..cursor];
    let mut items: Vec<Suggestion> = Vec::new();
    for item in value
        .as_array()
        .or_else(|| value["items"].as_array())
        .into_iter()
        .flatten()
    {
        if item["insertTextFormat"] == 2
            || !item["command"].is_null()
            || item["additionalTextEdits"]
                .as_array()
                .is_some_and(|edits| !edits.is_empty())
        {
            continue;
        }
        let (range, insert) = if let Some(edit) = item.get("textEdit") {
            let range = &edit["range"];
            if range["start"]["line"] != row || range["end"]["line"] != row {
                continue;
            }
            let col = |part: &str| {
                byte_column(line, range[part]["character"].as_u64()?).map(|b| line_start + b)
            };
            let (Some(start), Some(end), Some(text)) =
                (col("start"), col("end"), edit["newText"].as_str())
            else {
                continue;
            };
            if start != prefix_start || end != cursor {
                continue;
            }
            (start..end, text)
        } else {
            let Some(insert) = item["insertText"]
                .as_str()
                .or_else(|| item["label"].as_str())
            else {
                continue;
            };
            (prefix_start..cursor, insert)
        };
        if insert.is_empty()
            || insert.len() > 256
            || !insert.starts_with(prefix)
            || insert == prefix
            || insert.chars().any(char::is_control)
            || items.iter().any(|i| i.insert == insert)
        {
            continue;
        }
        items.push(Suggestion {
            range,
            insert: insert.into(),
        });
        if items.len() == 30 {
            break;
        }
    }
    items
}

struct Session {
    _server: Server,
    input: std::process::ChildStdin,
    frames: mpsc::Receiver<io::Result<Value>>,
    diagnostics: Vec<Diagnostic>,
}

fn byte_column(line: &str, units: u64) -> Option<usize> {
    let mut remaining = usize::try_from(units).ok()?;
    for (byte, c) in line.char_indices() {
        if remaining == 0 {
            return Some(byte);
        }
        remaining = remaining.checked_sub(c.len_utf16())?;
    }
    (remaining == 0).then_some(line.len())
}

fn location(root: &Path, value: &Value) -> Option<crate::search::Hit> {
    let uri = value["uri"]
        .as_str()
        .or_else(|| value["targetUri"].as_str())?;
    if !uri.starts_with("file:///") {
        return None;
    }
    let raw = String::from_utf8(decoded(uri)?).ok()?;
    #[cfg(windows)]
    let raw = raw.strip_prefix('/')?.replace('/', "\\");
    let candidate = Path::new(&raw);
    if !candidate.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if raw.starts_with("\\\\") || raw.get(2..)?.contains(':') {
        return None;
    }
    let path = candidate.canonicalize().ok()?;
    if !path.starts_with(root)
        || path.extension()? != "rs"
        || path.metadata().ok()?.len() > MAX_DOCUMENT
    {
        return None;
    }
    let doc = crate::document::Document::open(root, &path).ok()?;
    let range = value.get("targetSelectionRange").unwrap_or(&value["range"]);
    let row = usize::try_from(range["start"]["line"].as_u64()?).ok()?;
    if range["start"]["line"] != range["end"]["line"] {
        return None;
    }
    let line = doc.text().split('\n').nth(row)?.trim_end_matches('\r');
    let offset = line.as_ptr() as usize - doc.text().as_ptr() as usize;
    let start = byte_column(line, range["start"]["character"].as_u64()?)?;
    let end = byte_column(line, range["end"]["character"].as_u64()?)?;
    let matched = line.get(start..end)?;
    if matched.is_empty() {
        return None;
    }
    Some(crate::search::Hit {
        path,
        line: row + 1,
        range: offset + start..offset + end,
        matched: matched.to_owned(),
        preview: line.trim().chars().take(180).collect(),
    })
}

pub fn navigate(
    root: &Path,
    file: &Path,
    expected: &str,
    offset: usize,
    kind: Navigation,
    trusted: bool,
    timeout: Duration,
) -> io::Result<Lookup> {
    if !trusted {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if let Navigation::Rename(name) = &kind
        && (name.is_empty()
            || name.len() > 128
            || name == "_"
            || !name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            || !name.chars().all(|c| c.is_alphanumeric() || c == '_'))
    {
        return Err(io::Error::other(
            "Enter the new Rust identifier in the replacement field",
        ));
    }
    let before = expected
        .get(..offset)
        .ok_or_else(|| io::Error::other("Invalid cursor position"))?;
    let position = json!({"line":before.bytes().filter(|&b|b==b'\n').count(),"character":before.rsplit('\n').next().unwrap_or_default().encode_utf16().count()});
    let root = root.canonicalize()?;
    let file = file.canonicalize()?;
    let mut session = start_session(&root, &file, true, timeout, Some(expected))?;
    let deadline = Instant::now() + timeout;
    let mut params = json!({"textDocument":{"uri":file_uri(&file)?},"position":position});
    let method = match &kind {
        Navigation::Rename(name) => {
            params["newName"] = json!(name);
            "textDocument/rename"
        }
        Navigation::Completion => "textDocument/completion",
        Navigation::Definition => "textDocument/definition",
        Navigation::References => {
            params["context"] = json!({"includeDeclaration":true});
            "textDocument/references"
        }
    };
    check_access(&root)?;
    write_frame(
        &mut session.input,
        &json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
    )?;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let frame = session
            .frames
            .recv_timeout(deadline - now)
            .map_err(|_| io::Error::other("No navigation response"))??;
        if frame.get("method").is_some() {
            answer_server_request(&mut session.input, &frame)?;
            continue;
        }
        if frame["id"] != 2 {
            continue;
        }
        if frame.get("error").is_some() {
            return Err(io::Error::other("Language server rejected navigation"));
        }
        check_access(&root)?;
        if let Navigation::Rename(name) = &kind {
            return Ok(Lookup::Rename(plan_rename(
                &frame["result"],
                &file_uri(&file)?,
                expected,
                name,
            )?));
        }
        if matches!(kind, Navigation::Completion) {
            return Ok(Lookup::Completions(suggestions(
                &frame["result"],
                expected,
                offset,
            )));
        }
        let mut found = crate::search::Matches::default();
        let data = &frame["result"];
        let entries = match data {
            Value::Null => return Ok(Lookup::Locations(found)),
            Value::Array(list) => list.as_slice(),
            _ => std::slice::from_ref(data),
        };
        found.limited = entries.len() > 500;
        for entry in entries.iter().take(500) {
            if Instant::now() >= deadline {
                found.limited = true;
                break;
            }
            match location(&root, entry) {
                Some(hit) => found.hits.push(hit),
                None => found.skipped += 1,
            }
        }
        return Ok(Lookup::Locations(found));
    }
}

/// Read diagnostics for one saved Rust file in a workspace the user explicitly trusts.
pub fn diagnostics(
    root: &Path,
    file: &Path,
    trusted: bool,
    timeout: Duration,
) -> io::Result<Vec<Diagnostic>> {
    let session = start_session(root, file, trusted, timeout, None)?;
    check_access(root)?;
    Ok(session.diagnostics)
}
fn check_access(root: &Path) -> io::Result<()> {
    crate::policy::check(root, crate::policy::Action::EditorRead)?;
    crate::policy::check(root, crate::policy::Action::LanguageServer)
}
fn start_session(
    root: &Path,
    file: &Path,
    trusted: bool,
    timeout: Duration,
    expected: Option<&str>,
) -> io::Result<Session> {
    if !trusted {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "workspace must be trusted before starting rust-analyzer",
        ));
    }
    if timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "timeout must be positive",
        ));
    }
    let root = root.canonicalize()?;
    let file = file.canonicalize()?;
    if !file.starts_with(&root) || file.extension().is_none_or(|ext| ext != "rs") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file must be Rust source inside workspace",
        ));
    }
    if std::fs::metadata(&file)?.len() > MAX_DOCUMENT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source exceeds 2 MiB",
        ));
    }
    crate::policy::check(&root, crate::policy::Action::EditorRead)?;
    let source = std::fs::read_to_string(&file)?;
    if expected.is_some_and(|text| text != source) {
        return Err(io::Error::other("File changed before analysis"));
    }
    let workspace_uri = file_uri(&root)?;
    let file_uri = file_uri(&file)?;
    let deadline = Instant::now() + timeout;
    crate::policy::check(&root, crate::policy::Action::LanguageServer)?;
    let mut server = Server(
        Command::new("rust-analyzer")
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let stdout = server
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing language server output"))?;
    let mut stdin = server
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing language server input"))?;
    let (sender, receiver) = mpsc::sync_channel(16);
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let result = read_frame(&mut reader);
            let done = result.is_err();
            if sender.send(result).is_err() || done {
                break;
            }
        }
    });
    write_frame(
        &mut stdin,
        &json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{
                "processId":std::process::id(),
                "rootUri":workspace_uri,
                "capabilities":{"general":{"positionEncodings":["utf-16"]},"experimental":{"serverStatusNotification":true}},
            "workspaceFolders":[{"uri":workspace_uri,"name":"Kitweft workspace"}]
            }
        }),
    )?;
    let mut initialized = false;
    while Instant::now() < deadline {
        let frame = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("rust-analyzer did not initialize: {e}"),
                )
            })??;
        if frame["id"] == 1 {
            if frame.get("error").is_some() {
                return Err(io::Error::other("rust-analyzer initialization failed"));
            }
            initialized = true;
            break;
        }
        answer_server_request(&mut stdin, &frame)?;
    }
    if !initialized {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "rust-analyzer did not initialize",
        ));
    }
    write_frame(
        &mut stdin,
        &json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    )?;
    check_access(&root)?;
    write_frame(
        &mut stdin,
        &json!({
            "jsonrpc":"2.0", "method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":file_uri,"languageId":"rust","version":1,"text":source}}
        }),
    )?;
    let mut last = None;
    let mut quiescent = false;
    let mut received_at = None;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = if quiescent && last.is_some() {
            remaining.min(
                Duration::from_secs(3)
                    .saturating_sub(received_at.unwrap_or_else(Instant::now).elapsed()),
            )
        } else {
            remaining
        };
        if wait.is_zero() {
            return Ok(Session {
                _server: server,
                input: stdin,
                frames: receiver,
                diagnostics: last.unwrap(),
            });
        }
        match receiver.recv_timeout(wait) {
            Ok(Ok(frame)) => {
                answer_server_request(&mut stdin, &frame)?;
                if frame["method"] == "textDocument/publishDiagnostics"
                    && frame["params"]["uri"]
                        .as_str()
                        .is_some_and(|uri| same_file_uri(uri, &file_uri))
                {
                    last = Some(parse_diagnostics(&frame["params"]["diagnostics"]));
                    received_at = Some(Instant::now());
                }
                if frame["method"] == "experimental/serverStatus" {
                    let ready = frame["params"]["quiescent"] == true;
                    if ready && !quiescent {
                        // A preliminary empty publish can predate workspace loading.
                        received_at = Some(Instant::now());
                    }
                    quiescent = ready;
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) if quiescent && last.is_some() => {
                return Ok(Session {
                    _server: server,
                    input: stdin,
                    frames: receiver,
                    diagnostics: last.unwrap(),
                });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "rust-analyzer disconnected",
                ));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "rust-analyzer did not finish diagnostics",
    ))
}

fn parse_diagnostics(value: &Value) -> Vec<Diagnostic> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Diagnostic {
                line: u32::try_from(item["range"]["start"]["line"].as_u64()?)
                    .ok()?
                    .checked_add(1)?,
                column: u32::try_from(item["range"]["start"]["character"].as_u64()?)
                    .ok()?
                    .checked_add(1)?,
                severity: item["severity"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(3),
                message: item["message"].as_str()?.to_owned(),
            })
        })
        .collect()
}

fn answer_server_request(writer: &mut impl Write, frame: &Value) -> io::Result<()> {
    if frame.get("method").is_some()
        && let Some(id) = frame.get("id")
    {
        let result = match frame["method"].as_str() {
            Some("workspace/configuration") => json!([]),
            Some("window/workDoneProgress/create") => Value::Null,
            _ => Value::Null,
        };
        write_frame(writer, &json!({"jsonrpc":"2.0","id":id,"result":result}))?;
    }
    Ok(())
}

fn file_uri(path: &Path) -> io::Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path is not UTF-8"))?;
    #[cfg(windows)]
    let path = {
        let path = path.strip_prefix("\\\\?\\").unwrap_or(path);
        format!("/{}", path.replace('\\', "/"))
    };
    let bytes = path.as_bytes();
    let mut uri = String::from("file://");
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(uri)
}

fn decoded(uri: &str) -> Option<Vec<u8>> {
    let mut bytes = uri.strip_prefix("file://")?.as_bytes().iter().copied();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            out.push(((high << 4) | low) as u8);
        } else {
            out.push(byte);
        }
    }
    Some(out)
}
fn same_file_uri(a: &str, b: &str) -> bool {
    decoded(a).is_some_and(|left| decoded(b).is_some_and(|right| left == right))
}

pub(crate) fn write_frame(writer: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(value)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "language server request too large",
        ));
    }
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

pub(crate) fn read_frame(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    let mut header = String::new();
    for _ in 0..32 {
        header.clear();
        if std::io::Read::take(&mut *reader, 1025).read_line(&mut header)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "language server disconnected",
            ));
        }
        if header.len() > 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "LSP header too long",
            ));
        }
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            length =
                Some(value.trim().parse::<usize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid LSP length")
                })?);
        }
    }
    let length = length
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "LSP content length missing"))?;
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LSP response too large",
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_requires_one_file_and_no_overlaps() {
        let uri = "file:///project/main.rs";
        let edit = json!({"newText":"renamed","range":{"start":{"line":0,"character":3},"end":{"line":0,"character":6}}});
        let mut value = json!({"changes":{(uri):[edit]}});
        assert_eq!(
            plan_rename(&value, uri, "🦀 foo", "renamed")
                .unwrap()
                .updated,
            "🦀 renamed"
        );
        value["changes"][uri] = json!([edit, edit]);
        assert!(plan_rename(&value, uri, "🦀 foo", "renamed").is_err());
        value["changes"][uri] = json!([edit]);
        value["changes"]["file:///other.rs"] = json!([edit]);
        assert!(plan_rename(&value, uri, "🦀 foo", "renamed").is_err());
    }
    #[test]
    fn completion_never_runs_commands_or_replaces_unselected_suffixes() {
        let value = json!({"items":[{"label":"sample"},{"label":"same","command":{}},{"label":"sample"},{"label":"samuel","additionalTextEdits":[{}]},{"label":"sample()","insertTextFormat":2},{"label":"other"}]});
        let source = "🦀 sam";
        assert_eq!(
            suggestions(&value, source, source.len()),
            [Suggestion {
                range: 5..8,
                insert: "sample".into()
            }]
        );
        assert!(suggestions(&value, source, 1).is_empty());
    }

    #[test]
    fn navigation_positions_reject_half_surrogates_and_foreign_paths() {
        let root = std::env::temp_dir().join(format!("kw-navigation-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("a 한글.rs");
        std::fs::write(&path, "first\r\n🦀이름();").unwrap();
        let mut value = json!({"uri":file_uri(&path).unwrap(),"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":4}}});
        let hit = location(&root, &value).unwrap();
        assert_eq!(hit.matched, "이름");
        assert_eq!(hit.range, 11..17);
        assert!(location(&root.join("sub"), &value).is_none());
        value["range"]["start"]["character"] = json!(1);
        assert!(location(&root, &value).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires installed rust-analyzer on an isolated temporary project"]
    fn installed_definition_on_unicode_source() {
        let root = std::env::temp_dir().join(format!("kw-lsp-nav-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\n[package]\nname='navigation'\nversion='0.1.0'\nedition='2024'\n",
        )
        .unwrap();
        let path = root.join("src/main.rs");
        let source = "fn sample() {}\nfn main() { let _ = \"한글🦀\"; sample(); }\n";
        std::fs::write(&path, source).unwrap();
        let result = navigate(
            &root,
            &path,
            source,
            source.rfind("sample").unwrap() + 2,
            Navigation::Definition,
            true,
            Duration::from_secs(45),
        );
        let references = navigate(
            &root,
            &path,
            source,
            source.find("sample").unwrap() + 2,
            Navigation::References,
            true,
            Duration::from_secs(45),
        );
        let renamed = navigate(
            &root,
            &path,
            source,
            source.find("sample").unwrap() + 2,
            Navigation::Rename("example_fn".into()),
            true,
            Duration::from_secs(45),
        );
        let incomplete = source.replace("sample();", "sam");
        std::fs::write(&path, &incomplete).unwrap();
        let completion = navigate(
            &root,
            &path,
            &incomplete,
            incomplete.rfind("sam").unwrap() + 3,
            Navigation::Completion,
            true,
            Duration::from_secs(45),
        );
        std::fs::remove_dir_all(root).unwrap();
        let Lookup::Rename(plan) = renamed.unwrap() else {
            panic!()
        };
        assert_eq!(plan.updated, source.replace("sample", "example_fn"));
        let Lookup::Locations(refs) = references.unwrap() else {
            panic!()
        };
        assert!(
            refs.hits
                .iter()
                .any(|h| h.line == 2 && h.matched == "sample")
        );
        let Lookup::Completions(items) = completion.unwrap() else {
            panic!()
        };
        assert!(
            items.iter().any(|i| i.insert.starts_with("sample")),
            "{items:?}"
        );
        let Lookup::Locations(locations) = result.unwrap() else {
            panic!()
        };
        let hits = locations.hits;
        assert!(hits.iter().any(|h| h.line == 1 && h.matched == "sample"));
    }

    #[test]
    fn frames_and_utf16_positions() {
        let frame = json!({"method":"textDocument/publishDiagnostics","params":{"diagnostics":[{"range":{"start":{"line":1,"character":3}},"severity":1,"message":"bad"}]}});
        assert_eq!(
            parse_diagnostics(&frame["params"]["diagnostics"])[0],
            Diagnostic {
                line: 2,
                column: 4,
                severity: 1,
                message: "bad".into()
            }
        );
        let mut raw = Vec::new();
        write_frame(&mut raw, &frame).unwrap();
        assert_eq!(
            read_frame(&mut BufReader::new(raw.as_slice())).unwrap(),
            frame
        );
        assert!(
            file_uri(Path::new("/tmp/a (b)+c.rs"))
                .unwrap()
                .ends_with("a%20%28b%29%2Bc.rs")
        );
        assert!(same_file_uri(
            "file:///tmp/a%20(b)+c.rs",
            "file:///tmp/a%20%28b%29%2Bc.rs"
        ));
    }
    #[test]
    fn trust_gate_prevents_execution() {
        let result = diagnostics(
            Path::new("/tmp"),
            Path::new("/tmp/absent.rs"),
            false,
            Duration::from_secs(1),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    #[test]
    fn rejects_file_outside_trusted_root_before_server_start() {
        let root =
            std::env::temp_dir().join(format!("kitweft-lsp-boundary-{}", std::process::id()));
        let inside = root.join("project");
        std::fs::create_dir_all(&inside).unwrap();
        let outside = root.join("outside.rs");
        std::fs::write(&outside, "fn main() {}\n").unwrap();
        let result = diagnostics(&inside, &outside, true, Duration::from_secs(1));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    #[test]
    #[ignore = "starts local rust-analyzer in an isolated temporary project"]
    fn installed_rust_analyzer_reports_error() {
        let root = std::env::temp_dir().join(format!("kitweft-lsp (test)+{}", std::process::id()));
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\n[package]\nname = \"lsp-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let file = src.join("main.rs");
        std::fs::write(&file, "fn main() { let value = ; }\n").unwrap();
        let result = diagnostics(&root, &file, true, Duration::from_secs(35));
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let clean = diagnostics(&root, &file, true, Duration::from_secs(35));
        std::fs::remove_dir_all(&root).unwrap();
        let items = result.unwrap();
        assert!(
            items
                .iter()
                .any(|item| item.message.contains("expected expression")),
            "{items:?}"
        );
        assert!(clean.unwrap().is_empty());
    }
}
