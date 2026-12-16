//! Short-lived stdio discovery only. No tools/call or client-side capabilities.
use super::*;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};

const VERSION: &str = "2025-06-18";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid or unsupported MCP response",
    )
}

fn write(output: &mut impl Write, value: Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, &value)?;
    output.write_all(b"\n")?;
    output.flush()
}
fn response(input: &mut impl BufRead, id: u64, remaining: &mut u64) -> io::Result<Value> {
    for _ in 0..32 {
        let mut frame = Vec::new();
        let count = input
            .by_ref()
            .take(*remaining)
            .read_until(b'\n', &mut frame)?;
        if frame.last() != Some(&b'\n') {
            return Err(invalid());
        }
        *remaining -= count as u64;
        let mut message: Value = serde_json::from_slice(&frame).map_err(|_| invalid())?;
        if message["jsonrpc"] != "2.0" {
            return Err(invalid());
        }
        if message.get("id").is_none()
            && message["method"]
                .as_str()
                .is_some_and(|s| s.starts_with("notifications/"))
        {
            continue;
        }
        if message["id"] != id
            || message.get("method").is_some()
            || message.get("error").is_some()
            || !message["result"].is_object()
        {
            return Err(invalid());
        }
        return Ok(message["result"].take());
    }
    Err(invalid())
}

fn discover(mut input: impl BufRead, mut output: impl Write) -> io::Result<String> {
    let mut remaining = MAX_BYTES;
    write(
        &mut output,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"Kitweft","version":env!("CARGO_PKG_VERSION")}
        }}),
    )?;
    let hello = response(&mut input, 1, &mut remaining)?;
    if hello["protocolVersion"] != VERSION || !hello["capabilities"]["tools"].is_object() {
        return Err(invalid());
    }
    let version = hello["serverInfo"]["version"]
        .as_str()
        .filter(|s| declared_version(s))
        .ok_or_else(invalid)?;
    write(
        &mut output,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )?;
    let mut names = HashSet::new();
    let (mut read_only, mut destructive, mut open_world, mut incomplete) = (0, 0, 0, 0);
    let mut cursors = HashSet::new();
    let mut params = json!({});
    for id in 2..=17 {
        write(
            &mut output,
            json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params}),
        )?;
        let data = response(&mut input, id, &mut remaining)?;
        for tool in data["tools"].as_array().ok_or_else(invalid)? {
            let name = tool["name"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .ok_or_else(invalid)?;
            // Report explicit hints only. Missing or malformed hints never imply safe behavior.
            let hints = &tool["annotations"];
            let read = hints["readOnlyHint"].as_bool();
            let destroy = hints["destructiveHint"].as_bool();
            let external = hints["openWorldHint"].as_bool();
            read_only += usize::from(read == Some(true));
            destructive += usize::from(destroy == Some(true));
            open_world += usize::from(external == Some(true));
            incomplete += usize::from(
                read.is_none()
                    || external.is_none()
                    || (read != Some(true) && destroy.is_none())
                    || (read == Some(true) && destroy == Some(true)),
            );
            if !names.insert(name.to_owned()) || names.len() > 4096 {
                return Err(invalid());
            }
        }
        if data["nextCursor"].is_null() {
            return Ok(format!(
                "MCP server {version} · protocol {VERSION} · {} advertised tools · no tools called\nUnverified server hints · read-only {read_only} · destructive {destructive} · open-world {open_world} · incomplete or conflicting {incomplete}",
                names.len()
            ));
        }
        let cursor = data["nextCursor"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or_else(invalid)?;
        if !cursors.insert(cursor.to_owned()) {
            return Err(invalid());
        }
        params = json!({"cursor":cursor});
    }
    Err(invalid())
}

pub(super) fn inspect(mut command: Command) -> io::Result<Outcome> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let input = child.stdout.take().expect("piped stdout");
    let output = child.stdin.take().expect("piped stdin");
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::Builder::new()
        .name("kitweft-mcp".into())
        .spawn(move || {
            let _ = tx.send(discover(BufReader::new(input), output));
        });
    let result = reader.and_then(|_| {
        rx.recv_timeout(Duration::from_secs(12))
            .map_err(|_| io::Error::other("MCP discovery interrupted or timed out"))?
    });
    stop_inspection(&mut child)?;
    result.map(Outcome::Report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hello() -> String {
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":VERSION,"capabilities":{"tools":{}},"serverInfo":{"version":"0.3.0"}}}).to_string()+"\n"
    }
    #[test]
    fn discovery_is_paginated_and_never_calls_tools() {
        let data = hello()
            + r#"{"jsonrpc":"2.0","method":"notifications/message","params":{"data":"private"}}
{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"a"}],"nextCursor":"more"}}
{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"b"}]}}
"#;
        let mut out = Vec::new();
        let report = discover(data.as_bytes(), &mut out).unwrap();
        assert!(report.contains("2 advertised") && !report.contains("private"));
        let requests = String::from_utf8(out).unwrap();
        let frames = requests
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            frames
                .iter()
                .map(|f| f["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/list"
            ]
        );
        assert_eq!(frames[3]["params"]["cursor"], "more");
    }
    #[test]
    fn risk_hints_are_advisory_and_never_expose_server_text() {
        let data=hello()+&json!({"jsonrpc":"2.0","id":2,"result":{"tools":[
            {"name":"hidden-a","annotations":{"readOnlyHint":true,"openWorldHint":false}},
            {"name":"hidden-b","annotations":{"readOnlyHint":false,"openWorldHint":true,"destructiveHint":true}},
            {"name":"hidden-c","description":"private text"},
            {"name":"hidden-d","annotations":{"readOnlyHint":"true","openWorldHint":false}},
            {"name":"hidden-e","annotations":{"readOnlyHint":true,"openWorldHint":false,"destructiveHint":true}}
        ]}}).to_string()+"\n";
        let mut sent = Vec::new();
        let report = discover(data.as_bytes(), &mut sent).unwrap();
        assert!(
            report.contains(
                "read-only 2 · destructive 2 · open-world 1 · incomplete or conflicting 3"
            ),
            "{report}"
        );
        assert!(!report.contains("hidden") && !report.contains("private"));
        assert!(!String::from_utf8(sent).unwrap().contains("tools/call"));
    }
    #[test]
    fn unsolicited_requests_repeated_cursors_and_bad_ids_are_rejected() {
        for tail in [
            r#"{"jsonrpc":"2.0","id":2,"method":"sampling/createMessage"}"#,
            r#"{"jsonrpc":"2.0","id":4,"result":{"tools":[]}}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[],"nextCursor":"x"}}
{"jsonrpc":"2.0","id":3,"result":{"tools":[],"nextCursor":"x"}}"#,
        ] {
            assert!(discover((hello() + tail + "\n").as_bytes(), Vec::new()).is_err());
        }
        assert!(response(&mut &b"abcdef\n"[..], 1, &mut 3).is_err());
    }
}
