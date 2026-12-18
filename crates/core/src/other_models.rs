use crate::adapters::{Provider, Usage};
use serde_json::Value;
use std::{io, process::Command};

pub(crate) fn configure(
    cmd: &mut Command,
    provider: Provider,
    prompt: &str,
) -> io::Result<Vec<u8>> {
    match provider {
        Provider::Antigravity => {
            cmd.args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--mode",
                "plan",
                "--sandbox",
                "--disable-slash-commands",
            ]);
            let mut input = serde_json::to_vec(
                &serde_json::json!({"event":"user","message":{"content":prompt}}),
            )?;
            input.push(b'\n');
            return Ok(input);
        }
        Provider::Aider => {
            if !cfg!(unix) {
                return Err(io::Error::other("Aider stdin adapter requires Unix"));
            }
            cmd.args([
                "--chat-mode",
                "ask",
                "--no-git",
                "--no-auto-commits",
                "--no-check-update",
                "--no-analytics",
                "--no-pretty",
                "--no-stream",
                "--message-file",
                "/dev/stdin",
                "--chat-history-file",
                "/dev/null",
                "--input-history-file",
                "/dev/null",
            ]);
        }
        Provider::OpenCode => {
            cmd.args(["run", "--format", "json", "--agent", "plan"])
                .env(
                    "OPENCODE_CONFIG_CONTENT",
                    r#"{"permission":{"*":"deny"},"share":"disabled"}"#,
                )
                .env("OPENCODE_DISABLE_AUTOUPDATE", "true");
        }
        _ => return Err(io::Error::other("Invalid extra provider")),
    }
    Ok(prompt.as_bytes().to_owned())
}

pub(crate) fn response(provider: Provider, raw: &[u8]) -> io::Result<(io::Result<String>, Usage)> {
    let mut usage = Usage::default();
    let mut text = String::new();
    let mut failed = false;
    match provider {
        Provider::Antigravity => {
            let mut result = None;
            for line in raw
                .split(|b| *b == b'\n')
                .map(<[u8]>::trim_ascii)
                .filter(|l| !l.is_empty())
            {
                let event: Value = serde_json::from_slice(line)?;
                match event["event"].as_str() {
                    Some("result") if result.is_none() => result = Some(event),
                    Some("result") | None => {
                        return Err(io::Error::other("Invalid Antigravity stream"));
                    }
                    Some("error") => failed = true,
                    _ => {}
                }
            }
            let event = result.ok_or_else(|| io::Error::other("Missing Antigravity result"))?;
            let reply = &event["result"];
            // Cache reads and thinking are already included in input and output.
            usage.input_tokens = reply["usage"]["input_tokens"].as_u64();
            usage.output_tokens = reply["usage"]["output_tokens"].as_u64();
            if failed
                || reply["status"] != "SUCCESS"
                || reply.get("error").is_some_and(|v| !v.is_null() && v != "")
            {
                return Ok((Err(io::Error::other("Antigravity request failed")), usage));
            }
            text = reply["response"].as_str().unwrap_or_default().to_owned();
        }
        Provider::Ollama => {
            let v: Value = serde_json::from_slice(raw)?;
            if v["done"] != true || v.get("error").is_some() {
                return Err(io::Error::other("Local model returned an incomplete reply"));
            }
            text = v["response"].as_str().unwrap_or_default().to_string();
            usage.input_tokens = v["prompt_eval_count"].as_u64();
            usage.output_tokens = v["eval_count"].as_u64();
        }
        Provider::Aider => text = String::from_utf8_lossy(raw).trim().to_owned(),
        Provider::OpenCode => {
            let mut seen = std::collections::HashSet::new();
            let mut first = true;
            let mut missing_cost = false;
            for line in raw.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
                let line = line.trim_ascii();
                if line.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_slice::<Value>(line) else {
                    failed = true;
                    continue;
                };
                let part = &v["part"];
                match v["type"].as_str() {
                    Some("error") => failed = true,
                    Some("text") => text.push_str(part["text"].as_str().unwrap_or_default()),
                    Some("step_finish") => {
                        if let Some(id) = part["id"].as_str().filter(|id| !id.is_empty())
                            && !seen.insert(id.to_owned())
                        {
                            continue;
                        }
                        if let Some(n) = part["cost"].as_f64().filter(|n| n.is_finite() && *n >= 0.)
                        {
                            usage.cost_usd = Some(usage.cost_usd.unwrap_or(0.) + n)
                        } else {
                            missing_cost = true;
                        }
                        for (field, value) in [
                            ("input", &mut usage.input_tokens),
                            ("output", &mut usage.output_tokens),
                        ] {
                            let previous = if first { Some(0) } else { *value };
                            *value = previous.and_then(|total| {
                                total.checked_add(part["tokens"][field].as_u64()?)
                            });
                        }
                        first = false;
                    }
                    _ => {}
                }
            }
            usage.cost_partial = usage.cost_usd.is_some() && (missing_cost || failed);
            if failed {
                usage.input_tokens = None;
                usage.output_tokens = None;
            }
        }
        _ => return Err(io::Error::other("Invalid provider")),
    }
    Ok((
        if failed {
            Err(io::Error::other(
                "OpenCode reported an error or malformed event",
            ))
        } else if text.trim().is_empty() {
            Err(io::Error::other("Provider returned no answer"))
        } else {
            Ok(text)
        },
        usage,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_never_put_prompt_on_command_line() {
        for engine in [Provider::OpenCode, Provider::Aider, Provider::Antigravity]
            .into_iter()
            .filter(|p| *p != Provider::Aider || cfg!(unix))
        {
            let mut cmd = Command::new("unused");
            let input = configure(&mut cmd, engine, "never-in-args").unwrap();
            assert!(String::from_utf8(input).unwrap().contains("never-in-args"));
            assert!(
                !cmd.get_args()
                    .any(|s| s.to_string_lossy().contains("never-in-args"))
            );
        }
    }
    #[test]
    fn antigravity_one_turn_preserves_unknown_cost_and_rejects_partial_answers() {
        let provider = Provider::Antigravity;
        let mut cmd = Command::new("agy");
        let prompt = "first\n{\"event\":\"user\"}\n/second";
        let input = configure(&mut cmd, provider, prompt).unwrap();
        assert_eq!(input.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&input).unwrap(),
            serde_json::json!({"event":"user","message":{"content":prompt}})
        );
        let ok = r#"{"event":"result","result":{"status":"SUCCESS","response":"yes"}}"#;
        let (answer, usage) = response(
            provider,
            format!("{{\"event\":\"init\"}}\n{ok}\n").as_bytes(),
        )
        .unwrap();
        assert_eq!(answer.unwrap(), "yes");
        assert_eq!(
            (usage.cost_usd, usage.input_tokens, usage.output_tokens),
            (None, None, None)
        );
        for invalid in [
            format!("{ok}\n{ok}"),
            format!("{ok}\n{{"),
            r#"{"event":"init"}"#.into(),
        ] {
            assert!(response(provider, invalid.as_bytes()).is_err());
        }
        let failed = br#"{"event":"result","result":{"status":"ERROR","response":"partial","usage":{"input_tokens":3}}}"#;
        let (answer, usage) = response(provider, failed).unwrap();
        assert!(answer.is_err());
        assert_eq!(usage.input_tokens, Some(3));
    }
    #[test]
    fn mixed_step_coverage_does_not_create_a_fake_total() {
        let (_, usage) = response(
            Provider::OpenCode,
            br#"{"type":"text","part":{"text":"ok"}}
{"type":"step_finish","part":{"id":"a","cost":0.25,"tokens":{"input":4,"output":2}}}
{"type":"step_finish","part":{"id":"a","cost":0.25,"tokens":{"input":4,"output":2}}}
{"type":"step_finish","part":{"id":"b","tokens":{"output":1}}}
{"type":"step_finish","part":{"id":"c","cost":0.5,"tokens":{"input":5,"output":3}}}"#,
        )
        .unwrap();
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.output_tokens, Some(6));
        assert_eq!(usage.cost_usd, Some(0.75));
        assert!(usage.cost_partial);
    }
    #[test]
    fn error_event_keeps_reported_cost() {
        let (reply, usage) = response(
            Provider::OpenCode,
            br#"{"type":"step_finish","part":{"cost":0.125,"tokens":{"output":4}}}

{"type":"error"}"#,
        )
        .unwrap();
        assert!(reply.is_err());
        assert_eq!(usage.cost_usd, Some(0.125));
        assert!(usage.cost_partial);
        assert_eq!(usage.output_tokens, None);
    }
    #[test]
    fn parse_reported_fields() {
        let (reply, usage) = response(
            Provider::Ollama,
            br#"{"response":"answer","done":true,"eval_count":4,"prompt_eval_count":2}"#,
        )
        .unwrap();
        assert_eq!(reply.unwrap(), "answer");
        assert_eq!(usage.output_tokens, Some(4));
        let (reply,usage)=response(Provider::OpenCode,b"{\"type\":\"text\",\"part\":{\"text\":\"ok\"}}\n{\"type\":\"step_finish\",\"part\":{\"tokens\":{\"input\":12,\"output\":4}}}").unwrap();
        assert_eq!(reply.unwrap(), "ok");
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.cost_usd, None);
        assert_eq!(
            response(Provider::Aider, b"ok").unwrap().1.input_tokens,
            None
        );
    }
}
