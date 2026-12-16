//! Bounded loopback transport shared by model discovery, generation and embeddings.
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpStream},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) const PORT: u16 = 11434;
pub(crate) fn valid_model(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.to_ascii_lowercase().contains("cloud")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
}

#[derive(Default)]
pub(crate) enum Connection {
    #[default]
    Starting,
    Active(TcpStream),
    Stopped,
}
impl Connection {
    pub(crate) fn stop(&mut self) {
        if let Self::Active(socket) = std::mem::replace(self, Self::Stopped) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

pub(crate) enum Request<'a> {
    Models(Option<&'a Mutex<Connection>>),
    Generate(&'a [u8], &'a Mutex<Connection>),
    Embed(&'a [u8]),
}

fn tagged(model: &str) -> String {
    // Registry names are case-insensitive. Keep explicit tags as supplied.
    match model.rsplit_once(':') {
        Some((name, tag)) if !tag.contains('/') => format!("{}:{tag}", name.to_ascii_lowercase()),
        _ => format!("{}:latest", model.to_ascii_lowercase()),
    }
}

#[cfg(test)]
#[test]
fn local_identity_preserves_tag_case_and_registry_ports() {
    assert_eq!(tagged("Example"), tagged("example:latest"));
    assert_eq!(
        tagged("HOST:8080/Owner/Model"),
        "host:8080/owner/model:latest"
    );
    assert_ne!(tagged("example:Q4"), tagged("EXAMPLE:q4"));
}

pub(crate) fn models(port: u16, state: Option<&Mutex<Connection>>) -> io::Result<Vec<String>> {
    let raw = request(port, Request::Models(state))?;
    let data: serde_json::Value = serde_json::from_slice(&raw)?;
    let rows = data["models"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing Ollama model list"))?;
    let mut local = std::collections::BTreeSet::new();
    let mut remote = std::collections::BTreeSet::new();
    for row in rows {
        let Some(name) = row["name"].as_str().filter(|name| valid_model(name)) else {
            continue;
        };
        if !row["remote_host"].is_null() || !row["remote_model"].is_null() {
            remote.insert(tagged(name).to_ascii_lowercase());
        } else {
            local.insert(name.to_owned());
        }
    }
    Ok(local
        .into_iter()
        .filter(|name| !remote.contains(&tagged(name).to_ascii_lowercase()))
        .collect())
}

pub(crate) fn require_local(
    port: u16,
    model: &str,
    state: Option<&Mutex<Connection>>,
) -> io::Result<()> {
    let requested = tagged(model);
    if !valid_model(model)
        || !models(port, state)?
            .iter()
            .any(|name| tagged(name) == requested)
    {
        return Err(io::Error::other(
            "Model not confirmed local. Refresh the installed model list.",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn serve_catalog(listener: &std::net::TcpListener, rows: &str) {
    use std::io::BufRead;
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = io::BufReader::new(&mut stream);
    let mut lines = reader.by_ref().lines();
    assert_eq!(lines.next().unwrap().unwrap(), "GET /api/tags HTTP/1.0");
    let mut empty = false;
    for line in lines {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        empty |= line == "Content-Length: 0";
    }
    assert!(empty);
    write!(
        stream,
        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
        rows.len(),
        rows
    )
    .unwrap();
}

pub(crate) fn request(port: u16, request: Request<'_>) -> io::Result<Vec<u8>> {
    let (method, path, payload, timeout, limit) = match request {
        Request::Models(_) => ("GET", "tags", &[][..], 15, 1024 * 1024),
        Request::Generate(body, _) => ("POST", "generate", body, 110, 4 * 1024 * 1024),
        Request::Embed(body) => ("POST", "embed", body, 30, 1024 * 1024),
    };
    let state = match &request {
        Request::Models(state) => *state,
        Request::Generate(_, state) => Some(*state),
        Request::Embed(_) => None,
    };
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut stream = TcpStream::connect_timeout(&addr.into(), Duration::from_secs(2))?;
    if let Some(state) = state {
        let mut lock = state
            .lock()
            .map_err(|_| io::Error::other("Connection unavailable"))?;
        if matches!(*lock, Connection::Stopped) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        *lock = Connection::Active(stream.try_clone()?);
    }
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let header = format!(
        "{method} /api/{path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(payload)?;
    let start = Instant::now();
    let mut reply = Vec::new();
    let mut part = [0u8; 8192];
    loop {
        if start.elapsed() > Duration::from_secs(timeout) {
            return Err(io::Error::other("Ollama response timed out"));
        }
        match stream.read(&mut part) {
            Ok(0) => break,
            Ok(size) => {
                if reply.len() + size > limit {
                    return Err(io::Error::other("Ollama response too large"));
                }
                reply.extend_from_slice(&part[..size]);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if let Some(state) = state {
                    let lock = state
                        .lock()
                        .map_err(|_| io::Error::other("Connection unavailable"))?;
                    if matches!(*lock, Connection::Stopped) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                }
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    let split = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| io::Error::other("Invalid Ollama response"))?;
    let head = std::str::from_utf8(&reply[..split]).map_err(io::Error::other)?;
    let mut status = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_ascii_whitespace();
    if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) || status.next() != Some("200") {
        return Err(io::Error::other("Ollama returned an unsuccessful response"));
    }
    response_body(head, &reply[split + 4..])
}

pub(super) fn response_body(head: &str, body: &[u8]) -> io::Result<Vec<u8>> {
    let mut chunked = false;
    let mut length = None;
    for (key, value) in head.lines().filter_map(|line| line.split_once(':')) {
        let key = key.trim();
        if key.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return Err(io::ErrorKind::InvalidData.into());
            }
            chunked = true;
        } else if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            length = Some(value.trim().parse::<usize>().map_err(io::Error::other)?);
        }
    }
    if length.is_some_and(|n| chunked || n != body.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !chunked {
        return Ok(body.to_vec());
    }
    let mut out = Vec::new();
    let mut left = body;
    loop {
        let end = left
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| io::Error::other("Invalid chunk header"))?;
        let size = std::str::from_utf8(&left[..end]).map_err(io::Error::other)?;
        let size = usize::from_str_radix(size.split(';').next().unwrap_or(""), 16)
            .map_err(io::Error::other)?;
        left = &left[end + 2..];
        if size == 0 {
            return if left == b"\r\n"
                || (left.ends_with(b"\r\n\r\n")
                    && left[..left.len() - 4]
                        .split(|&c| c == b'\n')
                        .all(|line| line.contains(&b':')))
            {
                Ok(out)
            } else {
                Err(io::ErrorKind::InvalidData.into())
            };
        }
        if size > body.len()
            || out.len() + size > body.len()
            || left.len() < size + 2
            || &left[size..size + 2] != b"\r\n"
        {
            return Err(io::Error::other("Invalid chunk length"));
        }
        out.extend_from_slice(&left[..size]);
        left = &left[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_and_ambiguous_http_frames_are_rejected() {
        assert!(response_body("Content-Length: 7", b"short").is_err());
        assert!(response_body("Content-Length: 2\r\nContent-Length: 2", b"{}").is_err());
        assert!(
            response_body(
                "Content-Length: 5\r\nTransfer-Encoding: chunked",
                b"0\r\n\r\n"
            )
            .is_err()
        );
        assert!(response_body("Transfer-Encoding: chunked", b"1\r\nx\r\n0\r\n").is_err());
        assert!(response_body("Transfer-Encoding: chunked", b"ffffffffffffffff\r\n").is_err());
        assert_eq!(
            response_body(
                "Transfer-Encoding: chunked",
                b"2\r\n{}\r\n0\r\nX-End: ok\r\n\r\n"
            )
            .unwrap(),
            b"{}"
        );
    }
}
