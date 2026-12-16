use serde_json::Value;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
#[cfg(test)]
use std::time::Duration;

const MAX_FRAME: usize = 4 * 1024 * 1024;
const QUEUE: usize = 64;

/// One local Codex app-server process. Requests and responses are JSON values.
pub struct Transport {
    child: Option<Child>,
    outgoing: SyncSender<Vec<u8>>,
    incoming: Receiver<io::Result<Value>>,
}

impl Transport {
    #[cfg(test)]
    pub(crate) fn test_pair() -> (Self, Receiver<Vec<u8>>, SyncSender<io::Result<Value>>) {
        let (outgoing, requests) = mpsc::sync_channel(QUEUE);
        let (responses, incoming) = mpsc::sync_channel(QUEUE);
        (
            Self {
                child: None,
                outgoing,
                incoming,
            },
            requests,
            responses,
        )
    }

    pub fn open(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "workspace must be a directory",
            ));
        }
        let executable = find_codex(&root)?;
        // The server itself starts outside the workspace. A request chooses its cwd explicitly.
        let mut child = Command::new(executable)
            .args(["app-server", "--stdio"])
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (outgoing, writes) = mpsc::sync_channel::<Vec<u8>>(QUEUE);
        let (responses, incoming) = mpsc::sync_channel::<io::Result<Value>>(QUEUE);
        std::thread::Builder::new()
            .name("codex-stdin".into())
            .spawn(move || {
                let mut stdin = stdin;
                while let Ok(frame) = writes.recv() {
                    if stdin.write_all(&frame).is_err() || stdin.flush().is_err() {
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("codex-stdout".into())
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                loop {
                    match read_frame(&mut stdout) {
                        Ok(Some(frame)) => {
                            let parsed = serde_json::from_slice(&frame)
                                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
                            if responses.send(parsed).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = responses.send(Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "Codex server disconnected",
                            )));
                            break;
                        }
                        Err(error) => {
                            let recoverable = error.kind() == io::ErrorKind::InvalidData;
                            if responses.send(Err(error)).is_err() || !recoverable {
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            child: Some(child),
            outgoing,
            incoming,
        })
    }

    pub fn send(&self, message: Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        if bytes.len() >= MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Codex request is too large",
            ));
        }
        bytes.push(b'\n');
        self.outgoing.try_send(bytes).map_err(|error| match error {
            TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "Codex request queue is full")
            }
            TrySendError::Disconnected(_) => {
                io::Error::new(io::ErrorKind::BrokenPipe, "Codex server disconnected")
            }
        })
    }

    /// Returns immediately with None when no message is ready.
    pub fn receive(&self) -> io::Result<Option<Value>> {
        match self.incoming.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Codex server disconnected",
            )),
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(crate) fn find_codex(root: &Path) -> io::Result<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(
            std::env::split_paths(&path)
                .filter(|path| path.is_absolute())
                .map(|path| path.join("codex")),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join(".local/bin/codex"));
    }
    #[cfg(target_os = "macos")]
    paths.extend([
        PathBuf::from("/opt/homebrew/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
    ]);
    #[cfg(windows)]
    let paths = paths.into_iter().map(|p| p.with_extension("exe"));
    for candidate in paths {
        if let Ok(path) = fs::canonicalize(candidate)
            && path.is_file()
            && !path.starts_with(root)
        {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Codex CLI is not installed",
    ))
}

fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Incomplete Codex response",
                ))
            };
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        if bytes.len() + count > MAX_FRAME {
            input.skip_until(b'\n')?;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Codex response is too large",
            ));
        }
        let finished = available[count - 1] == b'\n';
        bytes.extend_from_slice(&available[..count]);
        input.consume(count);
        if finished {
            bytes.pop();
            return Ok(Some(bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_are_bounded_and_detect_disconnect() {
        let mut input = BufReader::new(b"{\"id\":1}\n{\"id\":2}\n".as_slice());
        assert_eq!(
            read_frame(&mut input).unwrap(),
            Some(b"{\"id\":1}".to_vec())
        );
        assert_eq!(
            read_frame(&mut input).unwrap(),
            Some(b"{\"id\":2}".to_vec())
        );
        assert_eq!(read_frame(&mut input).unwrap(), None);
        let mut data = vec![b'x'; MAX_FRAME + 1];
        data.extend_from_slice(b"\n{}\n");
        let mut oversized = BufReader::new(std::io::Cursor::new(data));
        assert_eq!(
            read_frame(&mut oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(read_frame(&mut oversized).unwrap(), Some(b"{}".to_vec()));
        let mut incomplete = b"{\"id\":1}".as_slice();
        assert_eq!(
            read_frame(&mut incomplete).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    #[ignore = "requires a configured local Codex CLI"]
    fn installed_codex_lists_workspace_threads() {
        let root = std::env::current_dir().unwrap();
        let transport = Transport::open(&root).unwrap();
        transport.send(json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"kitweft","title":"Kitweft","version":"0.1.0"}}})).unwrap();
        let response = wait_for(&transport, 1);
        assert!(response.get("result").is_some(), "{response}");
        transport.send(json!({"method":"initialized"})).unwrap();
        transport
            .send(json!({"id":2,"method":"thread/list","params":{"cwd":root,"limit":10}}))
            .unwrap();
        let response = wait_for(&transport, 2);
        assert!(
            response
                .pointer("/result/data")
                .and_then(Value::as_array)
                .is_some(),
            "{response}"
        );
    }

    fn wait_for(transport: &Transport, id: i64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        while std::time::Instant::now() < deadline {
            if let Some(message) = transport.receive().unwrap()
                && message.get("id").and_then(Value::as_i64) == Some(id)
            {
                return message;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("Codex server did not respond to request {id} within 45 seconds");
    }
}
