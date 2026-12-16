//! Local CLI metadata only. No context, credentials or container actions.
use super::*;

pub(super) fn report(kind: &Kind, capabilities: bool, output: &[u8]) -> io::Result<String> {
    let fail = || io::Error::other("Unexpected Docker CLI metadata");
    let (label, allowed): (&str, &[&str]) = match kind {
        Kind::Docker => (
            "Docker CLI",
            &[
                "build",
                "compose",
                "container",
                "context",
                "image",
                "info",
                "inspect",
                "logs",
                "network",
                "ps",
                "run",
                "stats",
                "version",
                "volume",
            ],
        ),
        Kind::Compose => (
            "Docker Compose",
            &[
                "build", "config", "down", "events", "exec", "images", "logs", "ps", "pull",
                "restart", "run", "start", "stop", "up", "version",
            ],
        ),
        _ => return Err(fail()),
    };
    let text = std::str::from_utf8(output).map_err(|_| fail())?.trim_end();
    if capabilities {
        let found = allowed
            .iter()
            .filter(|cmd| {
                text.lines().any(|line| {
                    line.starts_with("  ")
                        && line
                            .split_whitespace()
                            .next()
                            .is_some_and(|s| s.strip_suffix('*').unwrap_or(s) == **cmd)
                })
            })
            .copied()
            .collect::<Vec<_>>();
        if found.is_empty() {
            return Err(fail());
        }
        return Ok(format!("{label} · {}", found.join(", ")));
    }
    let v = if *kind == Kind::Docker {
        text.strip_prefix("Docker version ")
            .and_then(|s| s.split_once(','))
            .map(|(v, _)| v)
            .ok_or_else(fail)?
    } else {
        text.trim_start_matches('v')
    };
    if !declared_version(v)
        || !v.split('.').take(2).all(|n| n.parse::<u32>().is_ok())
        || !v.contains('.')
    {
        return Err(fail());
    }
    Ok(format!("{label} {v}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_only_known_options_and_version_fields() {
        assert_eq!(
            report(&Kind::Docker, false, b"Docker version 27.3.1, build secret").unwrap(),
            "Docker CLI 27.3.1"
        );
        assert_eq!(
            report(&Kind::Compose, false, b"v2.29.7-desktop.1\n").unwrap(),
            "Docker Compose 2.29.7-desktop.1"
        );
        assert_eq!(
            report(
                &Kind::Compose,
                true,
                b"  up  secret\n  xrun  hidden\n  ps   secret\n  ps duplicate"
            )
            .unwrap(),
            "Docker Compose · ps, up"
        );
        assert_eq!(
            report(&Kind::Docker, true, b"  compose*   plugin").unwrap(),
            "Docker CLI · compose"
        );
        assert!(report(&Kind::Docker, false, b"invalid").is_err());
        assert!(report(&Kind::Compose, false, b"2.29.7\nSECRET=value").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn metadata_does_not_receive_workspace_or_docker_environment() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-docker-meta-{}", std::process::id()));
        let root = dir.join("work");
        fs::create_dir_all(&root).unwrap();
        let exe = dir.join("docker");
        fs::write(
            &exe,
            r#"#!/bin/sh
set -eu
test "$HOME" = "$PWD" && test "$DOCKER_CONFIG" = "$HOME" || exit 5
test -z "${DOCKER_HOST:-}${DOCKER_CONTEXT:-}${COMPOSE_FILE:-}" || exit 6
case "$*" in
--version) echo 'Docker version 27.3.1, build data';;
--help) echo '  version   Example';;
*) exit 8;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let tool = Tool {
            name: "Docker CLI".into(),
            kind: Kind::Docker,
            executable: Some(exe),
        };
        assert!(prepare_mcp(&root, &tool).is_err());
        for (plan, expected) in [
            (prepare(&root, &tool, "").unwrap(), "Docker CLI 27.3.1"),
            (
                prepare_capabilities(&root, &tool).unwrap(),
                "Docker CLI · version",
            ),
        ] {
            let Outcome::Report(report) = launch(plan).unwrap() else {
                panic!()
            };
            assert_eq!(report, expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
