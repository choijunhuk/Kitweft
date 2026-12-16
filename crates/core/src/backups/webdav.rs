//! Reviewed single-snapshot Git and WebDAV transfers. Never restore or overwrite on download.
use super::*;
use crate::policy::{self, Action};
use std::process::{Command, Stdio};

pub struct Review {
    root: PathBuf,
    url: String,
    id: String,
    upload: Option<Vec<u8>>,
    token: bool,
}

fn object_id(url: &str) -> io::Result<&str> {
    let invalid =
        || io::Error::other("Use an HTTPS URL ending in the exact b…-…-….json snapshot name");
    let (authority, path) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or_else(invalid)?;
    let host = if let Some((host, port)) = authority.split_once(':') {
        if !port.parse::<u16>().is_ok_and(|n| n > 0) {
            return Err(invalid());
        }
        host
    } else {
        authority
    };
    if url.len() > 2048
        || host.len() > 253
        || host.split('.').any(|part| {
            part.is_empty()
                || part.len() > 63
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || path.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        })
    {
        return Err(invalid());
    }
    let id = path
        .rsplit('/')
        .next()
        .and_then(|v| v.strip_suffix(".json"))
        .ok_or_else(invalid)?;
    let mut parts = id.strip_prefix('b').ok_or_else(invalid)?.split('-');
    if id.len() > 64
        || !(0..3).all(|_| {
            parts
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        || parts.next().is_some()
    {
        return Err(invalid());
    }
    Ok(id)
}

fn authorize(root: &Path, upload: bool, token: bool) -> io::Result<()> {
    policy::check(root, Action::RemoteAccess)?;
    if upload {
        policy::check(root, Action::RemoteWrite)?;
    }
    if upload || token {
        policy::check(root, Action::Transfer)?;
    }
    if token {
        policy::check(root, Action::Secret)?;
    }
    Ok(())
}

pub fn review(
    root: &Path,
    settings: &Path,
    url: &str,
    upload: bool,
    token: bool,
) -> io::Result<Review> {
    let id = if let Some(git) = url.strip_prefix("git+") {
        let (repo, id) = git
            .split_once('#')
            .ok_or_else(|| io::Error::other("Use git+https://host/repository.git#snapshot-id"))?;
        if !repo.ends_with(".git")
            || id.contains('/')
            || object_id(&format!("{repo}/{id}.json"))? != id
        {
            return Err(io::Error::other("Invalid Git snapshot URL"));
        }
        if token {
            crate::remote::github_slug(repo).map_err(io::Error::other)?;
        }
        id.to_owned()
    } else {
        object_id(url)?.to_owned()
    };
    let root = root.canonicalize()?;
    authorize(&root, upload, token)?;
    let upload = if upload {
        let bytes = read_snapshot(&backup_dir(settings)?, &id)?;
        require_shared(&bytes, &id)?;
        Some(bytes)
    } else {
        None
    };
    Ok(Review {
        root,
        url: url.into(),
        id,
        upload,
        token,
    })
}

impl Review {
    pub fn summary(&self) -> String {
        let direction = if let Some(data) = &self.upload {
            format!(
                "Create only · {} bytes · may include local paths and group names",
                data.len()
            )
        } else {
            "Download to imported backups only".into()
        };
        let auth = if self.url.starts_with("git+") {
            if self.token {
                "Git · GitHub CLI login · kitweft-backups/<ID>"
            } else {
                "Git · no credentials · kitweft-backups/<ID>"
            }
        } else if self.token {
            "Send KITWEFT_WEBDAV_TOKEN"
        } else {
            "No credentials"
        };
        format!("{direction} · {auth} · {}", self.url)
    }
    pub fn confirm(self, settings: &Path, url: &str, token: bool) -> io::Result<String> {
        if self.url != url || self.token != token {
            return Err(io::Error::other(
                "Destination or authentication changed. Review again.",
            ));
        }
        authorize(&self.root, self.upload.is_some(), token)?;
        if let Some((remote, _)) = self
            .url
            .strip_prefix("git+")
            .and_then(|g| g.split_once('#'))
        {
            return super::git_sync::exchange(
                &self.root,
                settings,
                remote,
                &self.id,
                self.upload.as_deref(),
                token,
            );
        }
        let secret = if token {
            Some(crate::vault::Vault::system(&self.root)?.webdav_token()?)
        } else {
            None
        };
        self.exchange(settings, |body| {
            authorize(&self.root, body.is_some(), token)?;
            request(&self.url, body, secret.as_ref().map(|s| s.bytes()))
        })
    }
    fn exchange(
        &self,
        settings: &Path,
        mut send: impl FnMut(Option<&[u8]>) -> io::Result<(u16, Vec<u8>)>,
    ) -> io::Result<String> {
        let local = backup_dir(settings)?;
        if let Some(bytes) = &self.upload {
            if read_snapshot(&local, &self.id)? != *bytes {
                return Err(io::Error::other("Snapshot changed. Review again."));
            }
            require_shared(bytes, &self.id)?;
            match send(None)? {
                (404, _) => {}
                (200, existing) if existing == *bytes => {
                    return Ok(format!("Verified remote snapshot {}", self.id));
                }
                (200, _) => {
                    return Err(io::Error::other(
                        "Remote snapshot differs. Nothing uploaded.",
                    ));
                }
                (status, _) => {
                    return Err(io::Error::other(format!(
                        "WebDAV preflight returned {status}. Nothing uploaded."
                    )));
                }
            }
            let (status, _) = send(Some(bytes))?;
            if matches!(status, 200 | 204) {
                return Err(io::Error::other(
                    "WebDAV did not confirm creation. A remote file may have been replaced. Inspect it before retrying.",
                ));
            }
            if !matches!(status, 201 | 412) {
                return Err(io::Error::other(format!(
                    "WebDAV PUT returned {status}. Check the server before retrying."
                )));
            }
        }
        let (status, bytes) = send(None)?;
        if status != 200 {
            return Err(io::Error::other(format!(
                "WebDAV GET returned {status}. Remote contents unconfirmed."
            )));
        }
        if bytes.len() as u64 > MAX_SNAPSHOT {
            return Err(io::Error::other("WebDAV snapshot too large"));
        }
        require_shared(&bytes, &self.id)?;
        if let Some(expected) = &self.upload {
            if expected != &bytes {
                return Err(io::Error::other(
                    "Remote snapshot differs. No automatic overwrite.",
                ));
            }
            return Ok(format!("Verified remote snapshot {}", self.id));
        }
        import_shared(settings, &self.id, &bytes)
    }
}

fn curl() -> io::Result<Command> {
    #[cfg(windows)]
    let bin = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Missing system root"))?,
    )
    .join("System32/curl.exe");
    #[cfg(not(windows))]
    let bin = PathBuf::from("/usr/bin/curl");
    if !bin.is_absolute() {
        return Err(io::Error::other("Missing system curl"));
    }
    let mut cmd = Command::new(bin);
    cmd.env_clear();
    #[cfg(windows)]
    cmd.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    cmd.args([
        "--disable",
        "--silent",
        "--globoff",
        "--connect-timeout",
        "8",
        "--max-time",
        "30",
        "--max-filesize",
        &MAX_SNAPSHOT.to_string(),
        "--write-out",
        "%{http_code}",
    ]);
    Ok(cmd)
}

fn request(url: &str, body: Option<&[u8]>, token: Option<&[u8]>) -> io::Result<(u16, Vec<u8>)> {
    let mut cmd = curl()?;
    cmd.args(["--proto", "=https", "--url", url]);
    transfer(cmd, body, token)
}

fn transfer(
    mut cmd: Command,
    body: Option<&[u8]>,
    token: Option<&[u8]>,
) -> io::Result<(u16, Vec<u8>)> {
    if token.is_some_and(|s| {
        s.is_empty()
            || s.len() > 8192
            || !s
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(b))
    }) {
        return Err(io::Error::other("Invalid WebDAV bearer token"));
    }
    if body.is_some() {
        cmd.args([
            "--request",
            "PUT",
            "--header",
            "If-None-Match: *",
            "--header",
            "Content-Type: application/json",
        ]);
    }
    let mut child = cmd
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> io::Result<Vec<u8>> {
        let mut input = child.stdin.take().unwrap();
        if let Some(secret) = token {
            input.write_all(b"header = \"Authorization: Bearer ")?;
            input.write_all(secret)?;
            input.write_all(b"\"\n")?;
        }
        if let Some(bytes) = body {
            input.write_all(b"data-binary = ")?;
            serde_json::to_writer(
                &mut input,
                std::str::from_utf8(bytes).map_err(io::Error::other)?,
            )?;
            input.write_all(b"\n")?;
        }
        drop(input);
        let mut out = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(MAX_SNAPSHOT + 4)
            .read_to_end(&mut out)?;
        if out.len() as u64 > MAX_SNAPSHOT + 3 {
            return Err(io::Error::other("WebDAV response too large"));
        }
        Ok(out)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let mut out = result?;
    if !status.success() || out.len() < 3 {
        return Err(io::Error::other(
            "WebDAV transfer unconfirmed. Check server state before retrying.",
        ));
    }
    let code = std::str::from_utf8(&out[out.len() - 3..])
        .ok()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| io::Error::other("Invalid HTTP status"))?;
    out.truncate(out.len() - 3);
    Ok((code, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn git_review_rejects_credentials_for_other_hosts_and_invalid_refs() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        for url in [
            "git+https://example.org/team/store.git#b1-2-3",
            "git+https://github.com.evil.example/team/r.git#b1-2-3",
            "git+https://user@github.com/o/r.git#b1-2-3",
            "git+https://github.com/o/r.git#b1-2-3/other",
            "git+file:///root.git#b1-2-3",
        ] {
            assert!(review(&dir, &dir, url, false, true).is_err());
        }
        let plan = review(
            &dir,
            &dir,
            "git+https://github.com/team/backups.git#b1-2-3",
            false,
            true,
        )
        .unwrap();
        assert!(plan.summary().contains("GitHub CLI login"));
        assert!(!plan.summary().contains("KITWEFT_WEBDAV_TOKEN"));
    }

    #[test]
    fn rejects_credentials_redirect_syntax_and_unsafe_names() {
        assert_eq!(
            object_id("https://backup.example:8443/team/b123-4-5.json").unwrap(),
            "b123-4-5"
        );
        for u in [
            "http://x/b1-2-3.json",
            "https://a@x/b1-2-3.json",
            "https://x/../b1-2-3.json",
            "https://x/%2e/b1-2-3.json",
            "https://x/b1-2-3.json?token=1",
            "https://x/b1-2-3.json#fragment",
            "https://x/bad.json",
            "https://x:0/b1-2-3.json",
            "https://x/{a,b}/b1-2-3.json",
            "https://x/b1-2-3.json\n",
        ] {
            assert!(object_id(u).is_err(), "{u}");
        }
    }

    #[test]
    fn upload_checks_review_and_download_never_restores_or_overwrites() {
        let root = std::env::temp_dir().join(unique().unwrap());
        let from = root.join("from");
        let to = root.join("to");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(from.join("groups.json"), r#"{"project":"mobile"}"#).unwrap();
        fs::write(to.join("groups.json"), "{}").unwrap();
        let id = create_shareable(&from).unwrap().id;
        let original = read_snapshot(&backup_dir(&from).unwrap(), &id).unwrap();
        let review = Review {
            root: root.clone(),
            url: format!("https://example.invalid/{id}.json"),
            id: id.clone(),
            token: false,
            upload: Some(original.clone()),
        };
        let mut calls = 0;
        review
            .exchange(&from, |body| {
                calls += 1;
                if calls == 1 {
                    assert!(body.is_none());
                    return Ok((404, vec![]));
                }
                if let Some(data) = body {
                    assert_eq!(data, original);
                    Ok((412, vec![]))
                } else {
                    Ok((200, original.clone()))
                }
            })
            .unwrap();
        assert_eq!(calls, 3);
        for status in [200, 204, 201] {
            let mut requests = 0;
            let result = review.exchange(&from, |body| {
                requests += 1;
                match requests {
                    1 => Ok((404, vec![])),
                    2 => {
                        assert_eq!(body, Some(original.as_slice()));
                        Ok((status, vec![]))
                    }
                    3 => Ok((200, original.clone())),
                    _ => panic!("unexpected retry"),
                }
            });
            assert_eq!(result.is_ok(), status == 201);
            assert_eq!(requests, if status == 201 { 3 } else { 2 });
        }
        let mut other: Value = serde_json::from_slice(&original).unwrap();
        other["created_ms"] = json!(0);
        let different = serialized(&other).unwrap();
        assert!(
            review
                .exchange(&from, |body| {
                    assert!(body.is_none());
                    Ok((200, different.clone()))
                })
                .is_err()
        );
        fs::write(snapshot_path(&from, &id).unwrap(), &different).unwrap();
        assert!(review.exchange(&from, |_| panic!("stale upload")).is_err());
        let get = Review {
            upload: None,
            ..review
        };
        for response in [(302, original.clone()), (200, b"{}".to_vec())] {
            assert!(get.exchange(&to, |_| Ok(response.clone())).is_err());
        }
        get.exchange(&to, |body| {
            assert!(body.is_none());
            Ok((200, original.clone()))
        })
        .unwrap();
        assert!(get.exchange(&to, |_| Ok((200, different.clone()))).is_err());
        assert_eq!(fs::read(to.join("groups.json")).unwrap(), b"{}");
        assert_eq!(
            read_snapshot(&imported_dir(&to).unwrap(), &id).unwrap(),
            original
        );
        assert!(get.confirm(&to, "https://other.invalid", false).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loopback_transport_preserves_json_and_uses_create_only_put() {
        use std::{net::TcpListener, time::Duration};
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/b1-2-3.json", listener.local_addr().unwrap());
        let payload = serde_json::to_vec(&json!({"name":"한글 \" \\ \n","note":"@local"})).unwrap();
        let expected = payload.clone();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let until = std::time::Instant::now() + Duration::from_secs(6);
            let mut stream = loop {
                if let Ok((s, _)) = listener.accept() {
                    break s;
                }
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut b = [0; 1];
            while !bytes.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut b).unwrap();
                bytes.push(b[0]);
                assert!(bytes.len() < 8192);
            }
            let headers = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
            assert!(headers.starts_with("put /b1-2-3.json "));
            assert!(headers.contains("if-none-match: *\r\n"));
            assert!(headers.contains("authorization: bearer fixture-only\r\n"));
            let mut data = vec![0; expected.len()];
            stream.read_exact(&mut data).unwrap();
            assert_eq!(data, expected);
            stream
                .write_all(
                    b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                )
                .unwrap();
        });
        let mut cmd = curl().unwrap();
        cmd.args(["--proto", "=http", "--url", &endpoint]);
        let result = transfer(cmd, Some(&payload), Some(b"fixture-only"));
        server.join().unwrap();
        assert_eq!(result.unwrap(), (201, b"ok".to_vec()));
        assert!(transfer(curl().unwrap(), None, Some(b"fake\r\nInjected: yes")).is_err());
    }
}
